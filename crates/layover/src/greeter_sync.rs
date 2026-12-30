//! Atomic one-way state sync from Nate's session into `/var/lib/lamproom/greeter/`
//! so `layover-greeter` reflects user theme, OLED settings, dimmed Daypress plate,
//! and sanitized Switchyard counts without ever reading `$HOME`.

use anyhow::{Context, Result};
use layover_core::config::Config;
use layover_core::feeds::Reading;
use layover_core::greeter::{
    GreeterDropConfig, MAX_PNG_BYTES, SignalRail, read_bounded, read_text_bounded,
    signal_rail_from_reading, write_atomic_mode,
};
use layover_core::paths;
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::time::{SystemTime, UNIX_EPOCH};

const FILE_MODE: u32 = 0o640;

#[derive(Debug, Default)]
pub struct SyncReport {
    pub dir: String,
    pub writable: bool,
    pub wrote_theme: bool,
    pub wrote_config: bool,
    pub wrote_plate: bool,
    pub wrote_rail: bool,
}

const ACTIVE_RAIL_HEARTBEAT_SECS: u64 = 25;

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn dir_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return false };
    // SAFETY: a NUL-terminated path, ours for the length of the call.
    unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
}

/// What the greeter should mirror.
pub enum Sync {
    /// Everything, under this config.
    All(Box<Config>, Option<Reading>),
    /// Only Switchyard's counts.
    Rail(Option<Reading>),
}

/// Syncs on a thread of its own, since a plate takes a while to decode and
/// the daemon's loop must not wait for a disk. Requests that pile up become
/// one.
pub fn start() -> Sender<Sync> {
    let (ask, asked) = mpsc::channel::<Sync>();
    let _ = std::thread::Builder::new().name("greeter-sync".into()).spawn(move || {
        let mut told = None;
        while let Ok(first) = asked.recv() {
            let (mut cfg, mut yard) = (None, None);
            for s in std::iter::once(first).chain(asked.try_iter()) {
                yard = match s {
                    Sync::All(c, y) => {
                        cfg = Some(c);
                        y
                    }
                    Sync::Rail(y) => y,
                };
            }
            let done = match cfg {
                Some(cfg) => sync_all(&cfg, yard.as_ref()).map(drop),
                None => sync_signal_rail(yard.as_ref()).map(drop),
            };
            let why = done.err().map(|e| format!("{e:#}"));
            if let Some(w) = why.as_ref().filter(|_| why != told) {
                crate::log::log(&format!("greeter sync: {w}"));
            }
            told = why;
        }
    });
    ask
}

/// Write only the sanitized `signal-rail.json` file (called immediately on
/// Switchyard feed updates). Skips fsync when state is unchanged (unless active
/// jobs need a heartbeat refresh). Silently returns `Ok(false)` when the
/// greeter drop directory does not exist or is not writable by this user.
pub fn sync_signal_rail(yard: Option<&Reading>) -> Result<bool> {
    let dir = paths::greeter_dir();
    if !dir_writable(&dir) {
        return Ok(false);
    }
    let now = unix_now();
    let rail = signal_rail_from_reading(yard, now);
    let dst = dir.join("signal-rail.json");
    if let Ok(prev_raw) = read_text_bounded(&dst)
        && let Ok(prev) = serde_json::from_str::<SignalRail>(&prev_raw)
        && rail.same_state(&prev)
        && (!rail.has_active_jobs()
            || now.saturating_sub(prev.updated_at) < ACTIVE_RAIL_HEARTBEAT_SECS)
    {
        return Ok(false);
    }
    let json = serde_json::to_string_pretty(&rail)? + "\n";
    write_atomic_mode(&dst, json.as_bytes(), FILE_MODE)?;
    Ok(true)
}

/// Sync `theme.json`, `greeter.toml`, OLED-dimmed `plate.png`, and `signal-rail.json`
/// into `/var/lib/lamproom/greeter/`.
pub fn sync_all(cfg: &Config, yard: Option<&Reading>) -> Result<SyncReport> {
    let dir = paths::greeter_dir();
    let mut report = SyncReport { dir: dir.display().to_string(), ..SyncReport::default() };
    if !dir_writable(&dir) {
        return Ok(report);
    }
    report.writable = true;

    // 1. Theme JSON from bar-anchor (`$XDG_STATE_HOME/lamproom/theme.json`).
    if let Some(src) = bar_anchor::palette::theme_json_path()
        && let Ok(raw) = read_text_bounded(&src)
    {
        let dst = dir.join("theme.json");
        if read_text_bounded(&dst).ok().as_deref() != Some(raw.as_str()) {
            write_atomic_mode(&dst, raw.as_bytes(), FILE_MODE)?;
            report.wrote_theme = true;
        }
    }

    // 2. Greeter config subset (zero secrets, zero $HOME paths).
    let drop_cfg = GreeterDropConfig {
        backdrop: cfg.greeter.backdrop,
        hack: cfg.greeter.hack.clone(),
        idle_dim: cfg.greeter.idle_dim,
        idle_dark: cfg.greeter.idle_dark,
        dark_with: cfg.line.dark_with,
        show_rail: cfg.greeter.show_rail,
        default_user: cfg.greeter.default_user.clone(),
        default_session: cfg.greeter.default_session.clone(),
        care: cfg.care.clone(),
    };
    let toml_text = toml::to_string_pretty(&drop_cfg).context("serializing greeter.toml")?;
    let cfg_dst = dir.join("greeter.toml");
    if read_text_bounded(&cfg_dst).ok().as_deref() != Some(toml_text.as_str()) {
        write_atomic_mode(&cfg_dst, toml_text.as_bytes(), FILE_MODE)?;
        report.wrote_config = true;
    }

    // 3. Dimmed Daypress plate export (only when source PNG changes).
    let src_plate = paths::daypress_current_png();
    let dst_plate = dir.join("plate.png");
    let src_stamp = stamp_for(&src_plate);
    let stamp_file = dir.join(".plate.stamp");
    if let Some(stamp) = src_stamp
        && (read_text_bounded(&stamp_file).ok().as_deref() != Some(stamp.as_str())
            || !dst_plate.is_file())
        && let Ok(dimmed) = dim_png_bytes(&src_plate, 0.38, cfg.care.max_drive.min(0.55))
    {
        write_atomic_mode(&dst_plate, &dimmed, FILE_MODE)?;
        let _ = write_atomic_mode(&stamp_file, stamp.as_bytes(), FILE_MODE);
        report.wrote_plate = true;
    }

    // 4. Sanitized Switchyard rail: do not clobber the daemon's live rail when
    // invoked from `layover sync-greeter` without a reading.
    if yard.is_some() || !dir.join("signal-rail.json").is_file() {
        report.wrote_rail = sync_signal_rail(yard)?;
    }
    Ok(report)
}

fn stamp_for(path: &Path) -> Option<String> {
    let m = std::fs::metadata(path).ok()?;
    let (secs, nanos) = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or((0, 0), |d| (d.as_secs(), d.subsec_nanos()));
    Some(format!("{secs}:{nanos}:{}", m.len()))
}

fn dim_png_bytes(path: &Path, dim_scale: f32, max_drive: f32) -> Result<Vec<u8>> {
    let bytes = read_bounded(path, MAX_PNG_BYTES)?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    // Palettes, few bits and 16 bits all come out as 8 bits a channel.
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info()?;
    let buf_len = reader
        .output_buffer_size()
        .ok_or_else(|| anyhow::anyhow!("PNG output buffer too large"))?;
    let mut raw = vec![0u8; buf_len];
    let info = reader.next_frame(&mut raw)?;
    let w = info.width;
    let h = info.height;
    let src = &raw[..info.buffer_size()];
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let max_d = (cx * cx + cy * cy).sqrt().max(1.0);
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for i in 0..(w as usize) * (h as usize) {
        let (r, g, b) = match info.color_type {
            png::ColorType::Rgb => (src[i * 3], src[i * 3 + 1], src[i * 3 + 2]),
            png::ColorType::Rgba => {
                let a = src[i * 4 + 3] as f32 / 255.0;
                (
                    (src[i * 4] as f32 * a) as u8,
                    (src[i * 4 + 1] as f32 * a) as u8,
                    (src[i * 4 + 2] as f32 * a) as u8,
                )
            }
            png::ColorType::Grayscale => (src[i], src[i], src[i]),
            png::ColorType::GrayscaleAlpha => {
                let a = src[i * 2 + 1] as f32 / 255.0;
                let v = (src[i * 2] as f32 * a) as u8;
                (v, v, v)
            }
            png::ColorType::Indexed => anyhow::bail!("indexed PNG unsupported"),
        };
        let px = (i % w as usize) as f32;
        let py = (i / w as usize) as f32;
        let dist = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() / max_d;
        let f = dim_scale * (1.0 - dist * 0.35).clamp(0.55, 1.0);
        let scale = |v: u8| ((v as f32 / 255.0 * f).min(max_drive) * 255.0).round() as u8;
        rgb.push(scale(r));
        rgb.push(scale(g));
        rgb.push(scale(b));
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header()?;
        writer.write_image_data(&rgb)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plate_of_any_depth_is_read() {
        let path = std::env::temp_dir().join(format!("layover-plate-{}.png", std::process::id()));
        let write = |color, depth, palette: Option<&[u8]>, data: &[u8]| {
            let mut enc = png::Encoder::new(std::fs::File::create(&path).unwrap(), 2, 1);
            enc.set_color(color);
            enc.set_depth(depth);
            if let Some(p) = palette {
                enc.set_palette(p.to_vec());
            }
            enc.write_header().unwrap().write_image_data(data).unwrap();
        };
        let pixels = || {
            let out = dim_png_bytes(&path, 1.0, 1.0).unwrap();
            let mut r = png::Decoder::new(std::io::Cursor::new(out)).read_info().unwrap();
            let mut buf = vec![0; r.output_buffer_size().unwrap()];
            r.next_frame(&mut buf).unwrap();
            buf
        };
        write(png::ColorType::Rgb, png::BitDepth::Eight, None, &[200, 0, 0, 0, 0, 100]);
        let want = pixels();
        assert!(want[0] > 0 && want[5] > 0);
        write(
            png::ColorType::Indexed,
            png::BitDepth::One,
            Some(&[200, 0, 0, 0, 0, 100]),
            &[0b0100_0000],
        );
        assert_eq!(pixels(), want);
        write(
            png::ColorType::Rgb,
            png::BitDepth::Sixteen,
            None,
            &[200, 200, 0, 0, 0, 0, 0, 0, 0, 0, 100, 100],
        );
        assert_eq!(pixels(), want);
        std::fs::remove_file(&path).unwrap();
    }
}
