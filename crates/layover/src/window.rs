//! The saver in plain windows (winit), for Windows and macOS: one
//! borderless fullscreen window per monitor, the same renderer, care pass
//! and limiter as the Wayland saver, and the same hand-offs. On Windows it
//! is what `layover.scr /s` runs; the system's own screensaver settings
//! decide when. On Linux it runs only in a window for checking it
//! (`layover saver --window WxH`); the real saver there is `saver.rs`.

use anyhow::{Context, Result, anyhow};
use layover_core::config::Config;
use layover_hacks::Hack;
use layover_hacks::gpu::{self, Gpu};
use layover_hacks::renderer::{CareSettings, Frame, Placement, Renderer};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Fullscreen, Window, WindowId};

/// Input in the first moments is the click or key that started it.
const GRACE: Duration = Duration::from_millis(1200);
/// How far the pointer moves before it counts, in pixels.
const NUDGE: f64 = 12.0;

pub struct Options {
    pub hacks: Vec<&'static Hack>,
    pub run_for: Option<Duration>,
    /// A window of this size instead of every monitor in full.
    pub window: Option<[u32; 2]>,
    /// Write each drawn frame's first output as a PNG here, every this many
    /// seconds (checking a port without a screen to look at).
    pub shots: Option<(std::path::PathBuf, f32)>,
}

struct Out {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    format: wgpu::TextureFormat,
    /// Physical pixels.
    px: [u32; 2],
    /// Logical x, y, w, h on the desktop.
    logical: [f32; 4],
}

struct Saver {
    cfg: Config,
    opts: Options,
    instance: wgpu::Instance,
    gpu: Option<Gpu>,
    renderer: Option<Renderer>,
    outs: Vec<Out>,
    canvas: [f32; 2],
    origin: [f32; 2],
    started: Instant,
    last_frame: Instant,
    next_frame: Instant,
    seed: f32,
    pointer: Option<(f64, f64)>,
    bad: Vec<&'static str>,
    next_shot: f32,
    shots_taken: u32,
    failed: Option<anyhow::Error>,
}

impl Saver {
    fn open(&mut self, el: &ActiveEventLoop) -> Result<()> {
        let monitors: Vec<_> = match self.opts.window {
            Some(_) => vec![None],
            None => el.available_monitors().map(Some).collect(),
        };
        for m in monitors {
            let mut attrs =
                Window::default_attributes().with_title("Layover").with_decorations(false);
            attrs = match (&m, self.opts.window) {
                (Some(m), _) => attrs
                    .with_fullscreen(Some(Fullscreen::Borderless(Some(m.clone()))))
                    .with_position(m.position()),
                (None, Some([w, h])) => attrs.with_inner_size(winit::dpi::PhysicalSize::new(w, h)),
                _ => attrs,
            };
            let window = Arc::new(el.create_window(attrs).context("opening a window")?);
            if self.opts.window.is_none() {
                window.set_cursor_visible(false);
            }
            let scale = window.scale_factor();
            let size = window.inner_size();
            let pos = m.as_ref().map(|m| m.position()).unwrap_or_default();
            let logical = [
                (pos.x as f64 / scale) as f32,
                (pos.y as f64 / scale) as f32,
                (size.width as f64 / scale) as f32,
                (size.height as f64 / scale) as f32,
            ];
            let surface =
                self.instance.create_surface(window.clone()).context("creating a GPU surface")?;
            self.outs.push(Out {
                window,
                surface,
                format: wgpu::TextureFormat::Bgra8Unorm,
                px: [size.width.max(1), size.height.max(1)],
                logical,
            });
        }
        let min_x = self.outs.iter().map(|o| o.logical[0]).fold(f32::MAX, f32::min);
        let min_y = self.outs.iter().map(|o| o.logical[1]).fold(f32::MAX, f32::min);
        let max_x = self.outs.iter().map(|o| o.logical[0] + o.logical[2]).fold(0.0, f32::max);
        let max_y = self.outs.iter().map(|o| o.logical[1] + o.logical[3]).fold(0.0, f32::max);
        self.origin = [min_x, min_y];
        self.canvas = [(max_x - min_x).max(1.0), (max_y - min_y).max(1.0)];

        let gpu =
            Gpu::new(&self.instance, self.cfg.power.gpu, self.outs.first().map(|o| &o.surface))?;
        eprintln!("layover saver: drawing on {}", gpu.describe());
        for i in 0..self.outs.len() {
            self.configure(&gpu, i)?;
        }
        let care = CareSettings::from_config(&self.cfg.care);
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, care);
        let scale =
            self.outs.iter().map(|o| o.px[0] as f32 / o.logical[2].max(1.0)).fold(1.0, f32::max)
                * self.cfg.power.effective_scale();
        renderer.resize(
            self.canvas,
            [(self.canvas[0] * scale).round() as u32, (self.canvas[1] * scale).round() as u32],
        );
        renderer.set_outputs(&self.rects());
        renderer.set_antialias(self.cfg.saver.antialias);
        if let Some(deck) = layover_hacks::pictures::Deck::from_saver(&self.cfg.saver, self.seed) {
            renderer.set_pictures(deck);
            if let Some(h) = self.opts.hacks.iter().find(|h| h.pictures.is_some()) {
                renderer.pictures_ready(h);
            }
        }
        renderer.reset_limiter();
        renderer.reset_state();
        for hack in &self.opts.hacks {
            if let Err(e) = renderer.prepare(hack) {
                eprintln!("layover saver: leaving out {}: {e:#}", hack.id);
                self.bad.push(hack.id);
            }
        }
        self.renderer = Some(renderer);
        self.gpu = Some(gpu);
        Ok(())
    }

    fn rects(&self) -> Vec<[f32; 4]> {
        self.outs
            .iter()
            .map(|o| {
                [
                    o.logical[0] - self.origin[0],
                    o.logical[1] - self.origin[1],
                    o.logical[2],
                    o.logical[3],
                ]
            })
            .collect()
    }

    fn configure(&mut self, gpu: &Gpu, i: usize) -> Result<()> {
        let out = &mut self.outs[i];
        let caps = out.surface.get_capabilities(&gpu.adapter);
        // Plain (not sRGB) formats: the care pass writes drive levels.
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| anyhow!("the GPU can't present to this window"))?;
        let usage = if self.opts.shots.is_some() {
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC
        } else {
            wgpu::TextureUsages::RENDER_ATTACHMENT
        };
        out.surface.configure(
            &gpu.device,
            &wgpu::SurfaceConfiguration {
                usage,
                format,
                view_formats: vec![],
                alpha_mode: caps.alpha_modes[0],
                width: out.px[0],
                height: out.px[1],
                desired_maximum_frame_latency: 2,
                // A checking window may sit on a hidden workspace, where a
                // vsynced present would wait forever; pacing is ours anyway.
                present_mode: if self.opts.window.is_some() {
                    wgpu::PresentMode::AutoNoVsync
                } else {
                    wgpu::PresentMode::Fifo
                },
                color_space: wgpu::SurfaceColorSpace::Auto,
            },
        );
        out.format = format;
        Ok(())
    }

    fn draw(&mut self) -> Result<bool> {
        let now = Instant::now();
        let elapsed = now.duration_since(self.started).as_secs_f32();
        if self.opts.run_for.is_some_and(|d| elapsed >= d.as_secs_f32()) {
            return Ok(false);
        }
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(1.0);
        self.last_frame = now;
        let (hack, fade) = layover_hacks::showing(&self.opts.hacks, &self.cfg.care, elapsed);
        let hack = if self.bad.contains(&hack.id) {
            match self.opts.hacks.iter().find(|h| !self.bad.contains(&h.id)) {
                Some(h) => *h,
                None => return Ok(true),
            }
        } else {
            hack
        };
        let phase = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()
            % 86_400.0;
        let frame = Frame { hack, t: elapsed, phase, dt, seed: self.seed };
        let rects = self.rects();
        let gpu = self.gpu.as_ref().expect("gpu is ready");
        let renderer = self.renderer.as_mut().expect("renderer is ready");
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        if let Err(e) = renderer.draw_canvas(&mut enc, &frame) {
            eprintln!("layover saver: leaving out {}: {e:#}", hack.id);
            self.bad.push(hack.id);
            return Ok(true);
        }
        let shoot = self
            .opts
            .shots
            .as_ref()
            .is_some_and(|(_, every)| elapsed >= self.next_shot && *every > 0.0);
        let mut textures = vec![];
        let mut shot_buf = None;
        for (i, out) in self.outs.iter().enumerate() {
            let texture = match out.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(t)
                | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
                _ => continue,
            };
            let view = texture.texture.create_view(&Default::default());
            let place = Placement { rect: rects[i], px: out.px };
            renderer.draw_output(&mut enc, i, &view, out.format, &place, fade)?;
            if shoot && i == 0 {
                shot_buf = Some(copy_out(&gpu.device, &mut enc, &texture.texture));
            }
            textures.push(texture);
        }
        gpu.queue.submit(Some(enc.finish()));
        if let (Some((buf, w, h, row)), Some((dir, every))) = (shot_buf, self.opts.shots.as_ref()) {
            let path = dir.join(format!("{}-{:03}.png", hack.id, self.shots_taken));
            save_png(&gpu.device, &buf, w, h, row, self.outs[0].format, &path)?;
            self.shots_taken += 1;
            self.next_shot += every;
        }
        for t in textures {
            gpu.queue.present(t);
        }
        Ok(true)
    }
}

/// Copies a frame into a buffer it can be read back from.
fn copy_out(
    device: &wgpu::Device,
    enc: &mut wgpu::CommandEncoder,
    tex: &wgpu::Texture,
) -> (wgpu::Buffer, u32, u32, u32) {
    let (w, h) = (tex.width(), tex.height());
    let row = (w * 4).div_ceil(256) * 256;
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("shot"),
        size: (row * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    enc.copy_texture_to_buffer(
        tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    (buf, w, h, row)
}

fn save_png(
    device: &wgpu::Device,
    buf: &wgpu::Buffer,
    w: u32,
    h: u32,
    row: u32,
    format: wgpu::TextureFormat,
    path: &std::path::Path,
) -> Result<()> {
    buf.map_async(wgpu::MapMode::Read, .., |r| r.expect("mapping the screenshot buffer"));
    device
        .poll(wgpu::PollType::Wait { submission_index: None, timeout: None })
        .context("waiting for the GPU")?;
    let data = buf.get_mapped_range(..).context("reading back the screenshot")?;
    let bgra =
        matches!(format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let line = &data[(y * row) as usize..(y * row + w * 4) as usize];
        for p in line.as_chunks::<4>().0 {
            if bgra {
                rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
            } else {
                rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
            }
        }
    }
    drop(data);
    buf.unmap();
    let file =
        std::fs::File::create(path).with_context(|| format!("writing {}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&rgba)?;
    Ok(())
}

impl ApplicationHandler for Saver {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.outs.is_empty()
            && let Err(e) = self.open(el)
        {
            self.failed = Some(e);
            el.exit();
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let early = self.started.elapsed() < GRACE;
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !early =>
            {
                el.exit()
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, .. } if !early => el.exit(),
            WindowEvent::CursorMoved { position, .. } => {
                // A windowed check ignores the pointer: it is someone's desk.
                if self.opts.window.is_some() {
                    return;
                }
                match self.pointer {
                    Some((x, y))
                        if !early
                            && ((position.x - x).powi(2) + (position.y - y).powi(2)).sqrt()
                                > NUDGE =>
                    {
                        el.exit()
                    }
                    None => self.pointer = Some((position.x, position.y)),
                    _ => {}
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(i) = self.outs.iter().position(|o| o.window.id() == id) {
                    self.outs[i].px = [size.width.max(1), size.height.max(1)];
                    if let Some(gpu) = self.gpu.take() {
                        let r = self.configure(&gpu, i);
                        self.gpu = Some(gpu);
                        if let Err(e) = r {
                            self.failed = Some(e);
                            el.exit();
                        }
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                if self.renderer.is_none() || self.outs.first().map(|o| o.window.id()) != Some(id) {
                    return;
                }
                match self.draw() {
                    Ok(true) => {}
                    Ok(false) => el.exit(),
                    Err(e) => {
                        self.failed = Some(e);
                        el.exit();
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let now = Instant::now();
        if now >= self.next_frame {
            let fps = self.cfg.power.effective_fps().max(1);
            self.next_frame = now + Duration::from_secs_f64(1.0 / fps as f64);
            if let Some(o) = self.outs.first() {
                o.window.request_redraw();
            }
        }
        el.set_control_flow(ControlFlow::WaitUntil(self.next_frame));
    }
}

/// Shows `opts.hacks` until input, or for `opts.run_for`.
pub fn run(cfg: &Config, opts: Options) -> Result<()> {
    let el = EventLoop::new().context("no window system to open the saver on")?;
    let seed = (SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().subsec_nanos()
        % 1000) as f32
        / 1000.0;
    let now = Instant::now();
    let mut saver = Saver {
        cfg: cfg.clone(),
        opts,
        instance: gpu::instance(),
        gpu: None,
        renderer: None,
        outs: vec![],
        canvas: [1.0, 1.0],
        origin: [0.0, 0.0],
        started: now,
        last_frame: now,
        next_frame: now,
        seed,
        pointer: None,
        bad: vec![],
        next_shot: 2.0,
        shots_taken: 0,
        failed: None,
    };
    el.run_app(&mut saver).context("the saver's event loop")?;
    // Surfaces go before their windows.
    for o in saver.outs.drain(..) {
        drop(o.surface);
        drop(o.window);
    }
    match saver.failed {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
