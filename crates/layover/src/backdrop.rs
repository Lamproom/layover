//! `layover backdrop`: fault-isolated headless GPU renderer streaming raw
//! length-prefixed BGRX frames over stdout so `layover-lock` never links or
//! initializes Vulkan in-process.
//!
//! Wire format per frame: `[u32_le width][u32_le height][width*height*4 BGRX]`.

use anyhow::{Context, Result, bail};
use layover_core::config::Config;
use layover_core::paths;
use layover_hacks::gpu::Gpu;
use layover_hacks::renderer::{CareSettings, Frame, Placement, Renderer};
use std::io::Write;
use std::time::{Duration, Instant};

const MAX_W: u32 = 1920;
const MAX_H: u32 = 540;
const MAX_FPS: u32 = 24;

pub fn cmd(rest: &[String]) -> Result<i32> {
    let mut hack_id = "night-mail".to_string();
    let mut width: u32 = 1280;
    let mut height: u32 = 360;
    let mut fps: u32 = 15;
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--hack" => {
                hack_id = it.next().ok_or_else(|| anyhow::anyhow!("--hack needs an id"))?.clone()
            }
            "--width" => {
                width =
                    it.next().ok_or_else(|| anyhow::anyhow!("--width needs a value"))?.parse()?;
            }
            "--height" => {
                height =
                    it.next().ok_or_else(|| anyhow::anyhow!("--height needs a value"))?.parse()?;
            }
            "--fps" => {
                fps = it.next().ok_or_else(|| anyhow::anyhow!("--fps needs a value"))?.parse()?;
            }
            other => bail!("unknown option `{other}` for `layover backdrop`"),
        }
    }
    width = width.clamp(160, MAX_W);
    height = height.clamp(90, MAX_H);
    fps = fps.clamp(1, MAX_FPS);

    // Die promptly if the parent lock screen exits or crashes.
    // SAFETY: plain prctl call with constant signal number.
    unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
    }

    let (cfg, _) = Config::load_or_salvage(&paths::config_file());
    let hack = layover_hacks::find(&hack_id)
        .filter(|h| h.pictures.is_none())
        .or_else(|| layover_hacks::find("night-mail"))
        .or_else(|| layover_hacks::HACKS.iter().find(|h| h.pictures.is_none()))
        .ok_or_else(|| anyhow::anyhow!("no procedural hack available"))?;

    let gpu = Gpu::headless().context("initializing headless GPU for backdrop")?;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let canvas = [width as f32, height as f32];
    let care = CareSettings::from_config(&cfg.care);
    let mut renderer = Renderer::new(&gpu.device, &gpu.queue, care);
    renderer.resize(canvas, [width, height]);
    renderer.set_outputs(&[[0.0, 0.0, canvas[0], canvas[1]]]);
    renderer.reset_limiter();
    renderer.reset_state();
    renderer.prepare(hack).context("preparing backdrop shader")?;
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("backdrop-target"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let unpadded_bpr = width * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded_bpr = unpadded_bpr.div_ceil(align) * align;
    let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("backdrop-readback"),
        size: (padded_bpr as u64) * (height as u64),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let seed = (std::process::id() as f32 * 0.137).fract();
    let started = Instant::now();
    let interval = Duration::from_secs_f64(1.0 / fps as f64);
    let mut out = std::io::stdout().lock();
    let mut frame_buf = vec![0u8; (width as usize) * (height as usize) * 4];
    let mut last_t = 0.0f32;
    let wall_base = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);

    loop {
        let tick = Instant::now();
        let elapsed = started.elapsed().as_secs_f32();
        let t = elapsed + 12.0;
        let phase = wall_base + elapsed as f64;
        let dt = (t - last_t).clamp(0.0, 0.25);
        last_t = t;
        let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("backdrop-frame"),
        });
        let frame = Frame { hack, t, phase, dt, seed };
        let placement = Placement { rect: [0.0, 0.0, canvas[0], canvas[1]], px: [width, height] };
        if renderer.draw_canvas(&mut enc, &frame).is_err()
            || renderer.draw_output(&mut enc, 0, &view, format, &placement, 1.0).is_err()
        {
            return Ok(1);
        }
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        gpu.queue.submit([enc.finish()]);
        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        if rx.recv().ok().and_then(Result::ok).is_none() {
            return Ok(1);
        }
        {
            let Ok(mapped) = slice.get_mapped_range() else {
                return Ok(1);
            };
            for row in 0..height as usize {
                let src = &mapped
                    [row * padded_bpr as usize..row * padded_bpr as usize + unpadded_bpr as usize];
                let dst =
                    &mut frame_buf[row * unpadded_bpr as usize..(row + 1) * unpadded_bpr as usize];
                // RGBA -> BGRX for Cairo Format::Rgb24 on little-endian.
                for (s, d) in
                    src.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<4>().0.iter_mut())
                {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 0xFF;
                }
            }
        }
        readback.unmap();

        let header = [width.to_le_bytes(), height.to_le_bytes()].concat();
        if out.write_all(&header).is_err()
            || out.write_all(&frame_buf).is_err()
            || out.flush().is_err()
        {
            // Parent closed pipe: exit cleanly.
            return Ok(0);
        }
        let spent = tick.elapsed();
        if spent < interval {
            std::thread::sleep(interval - spent);
        }
    }
}
