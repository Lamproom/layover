//! Fault-isolated backdrop client for `layover-lock`.
//! Spawns `layover backdrop --hack <id> --width <W> --height <H>` as a child
//! process so `layover-lock` itself never links or initializes Vulkan. If the
//! child fails, hangs, or exits, the frame clears so the lock screen falls back
//! cleanly to Daypress or `#000000` instead of holding a frozen image on OLED.

use layover_ui::plate::BackdropImage;
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
use std::time::{Duration, Instant};

/// Frames older than this are ignored so a hung worker never freezes an image on OLED.
const FRAME_TTL: Duration = Duration::from_secs(4);

pub struct BackdropWorker {
    frame: Arc<Mutex<Option<(BackdropImage, Instant)>>>,
    stop: Arc<AtomicBool>,
    child_pid: Arc<AtomicU32>,
    pub dims: (u32, u32),
}

impl BackdropWorker {
    pub fn start(hack: String, width: u32, height: u32, wake: Sender<()>) -> Self {
        let frame = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let child_pid = Arc::new(AtomicU32::new(0));

        let f_ref = frame.clone();
        let s_ref = stop.clone();
        let p_ref = child_pid.clone();

        let _ = std::thread::Builder::new().name("backdrop".into()).spawn(move || {
            let exe = find_layover_bin();
            let spawned = Command::new(exe)
                .args([
                    "backdrop",
                    "--hack",
                    &hack,
                    "--width",
                    &width.to_string(),
                    "--height",
                    &height.to_string(),
                    "--fps",
                    "15",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn();
            let Ok(mut child) = spawned else { return };
            let Some(mut stdout) = child.stdout.take() else {
                let _ = child.kill();
                let _ = child.wait();
                return;
            };
            p_ref.store(child.id(), Ordering::Release);

            let mut header = [0u8; 8];
            while !s_ref.load(Ordering::Relaxed) {
                if stdout.read_exact(&mut header).is_err() {
                    break;
                }
                let fw = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
                let fh = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
                let Some(byte_len) = (fw as usize)
                    .checked_mul(fh as usize)
                    .and_then(|p| p.checked_mul(4))
                    .filter(|n| *n > 0 && *n <= 16 * 1024 * 1024)
                else {
                    break;
                };
                let mut buf = vec![0u8; byte_len];
                if stdout.read_exact(&mut buf).is_err() {
                    break;
                }
                if let Some(img) = BackdropImage::from_bgrx(fw, fh, buf) {
                    if let Ok(mut slot) = f_ref.lock() {
                        *slot = Some((img, Instant::now()));
                    }
                    let _ = wake.send(());
                }
            }
            // Clear stale frame on EOF/error and wake the UI to fall back immediately.
            if let Ok(mut slot) = f_ref.lock() {
                *slot = None;
            }
            let _ = wake.send(());
            // Clear pid before reaping so Drop never signals a recycled PID.
            p_ref.store(0, Ordering::Release);
            let _ = child.kill();
            let _ = child.wait();
        });

        Self { frame, stop, child_pid, dims: (width, height) }
    }

    pub fn latest(&self) -> Option<BackdropImage> {
        let now = Instant::now();
        self.frame.lock().ok().and_then(|g| {
            let (img, at) = g.as_ref()?;
            (now.saturating_duration_since(*at) <= FRAME_TTL).then(|| img.clone())
        })
    }
}

impl Drop for BackdropWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Non-blocking SIGKILL; the reader thread owns `Child` and reaps it
        // in `wait()` so dim/wake cycles neither stall unlock nor leave zombies.
        let pid = self.child_pid.swap(0, Ordering::AcqRel);
        if pid != 0 {
            // SAFETY: positive pid came directly from our own spawned child before clear.
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }
}

fn find_layover_bin() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("layover")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("layover"))
}
