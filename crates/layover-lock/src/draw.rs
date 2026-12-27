//! The lock screen's picture, drawn by cairo into shared memory: pure black,
//! a dim clock, and the password field. Everything lit drifts together once
//! a minute, so nothing rests on the same pixels (rule one in
//! `docs/design.md`).

use crate::prompt::Status;
use anyhow::{Context as _, Result, ensure};
use cairo::{Context, Format, ImageSurface};
use pango::prelude::*;
use std::f64::consts::{PI, TAU};

type Color = (f64, f64, f64);

/// Layover's palette (Nord).
const SLATE: Color = rgb(0x4C566A);
const SNOW: Color = rgb(0xD8DEE9);
const FROST: Color = rgb(0x88C0D0);
const RED: Color = rgb(0xBF616A);
const AMBER: Color = rgb(0xEBCB8B);

const fn rgb(hex: u32) -> Color {
    (
        ((hex >> 16) & 0xFF) as f64 / 255.0,
        ((hex >> 8) & 0xFF) as f64 / 255.0,
        (hex & 0xFF) as f64 / 255.0,
    )
}

const FONT: &str = "PragmataPro Liga, PragmataPro, monospace";

/// The group (clock, date, field, messages) at scale 1, in logical pixels.
const GROUP_W: f64 = 460.0;
const GROUP_H: f64 = 400.0;
const PILL_W: f64 = 340.0;
const PILL_H: f64 = 52.0;
/// The most dots the field shows.
const DOTS: usize = 20;

/// How much of the picture there is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    /// Black alone: the first frame, so the session locks without waiting
    /// for a font.
    Black,
    /// No text: shapes only, for when there is no font to draw with.
    Shapes,
    Full,
}

/// What every output shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    /// Hour and minute, local time.
    pub time: (u32, u32),
    pub date: String,
    /// Minutes since 1970, which place the drift.
    pub minute: u64,
    pub typed: usize,
    pub status: Status,
    pub caps: bool,
    pub note: String,
}

/// The most one output's buffer may take: a 16K output at scale 1 fits.
const MAX_BYTES: usize = 512 << 20;

/// An output's buffer, in pixels and bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferSize {
    pub width: i32,
    pub height: i32,
    pub stride: i32,
    pub bytes: usize,
}

impl BufferSize {
    /// For a `w` by `h` (logical) output at `scale`; None when it is more
    /// than any real output takes.
    pub fn of((w, h): (u32, u32), scale: u32) -> Option<BufferSize> {
        let side = |s: u32| i32::try_from(s.checked_mul(scale)?).ok();
        let (width, height) = (side(w)?, side(h)?);
        let stride = width.checked_mul(4)?;
        let bytes = usize::try_from(stride).ok()?.checked_mul(usize::try_from(height).ok()?)?;
        (bytes <= MAX_BYTES).then_some(BufferSize { width, height, stride, bytes })
    }
}

/// Whether a shared memory pool of `pool` bytes can take `more`. It grows to
/// at least twice its size, and the protocol counts its bytes in an i32: past
/// that, the compositor ends the connection and the lock with it.
pub fn pool_takes(pool: usize, more: usize) -> bool {
    // The pool rounds each buffer up to 64 bytes.
    let need = more.checked_next_multiple_of(64).and_then(|more| more.checked_add(pool));
    need.zip(pool.checked_mul(2)).is_some_and(|(need, twice)| need.max(twice) <= i32::MAX as usize)
}

/// Whether pango has any font to draw with. Without one it can't be trusted
/// to draw text at all.
pub fn has_fonts() -> bool {
    !pangocairo::FontMap::default().list_families().is_empty()
}

/// How far the group sits from the middle of a `w` by `h` output during
/// `minute`: up to 6% each way, and never so far that it leaves the output.
/// The two periods share no factor, so it takes a day and a half to repeat.
pub fn drift(minute: u64, w: f64, h: f64) -> (f64, f64) {
    let u = unit(w, h);
    let room = |side: f64, group: f64| (side * 0.06).min((side - group * u) / 2.0).max(0.0);
    let turn = |period: u64| (minute % period) as f64 / period as f64 * TAU;
    ((room(w, GROUP_W) * turn(47).sin()).round(), (room(h, GROUP_H) * turn(43).cos()).round())
}

/// Everything's scale on an output of this size.
fn unit(w: f64, h: f64) -> f64 {
    (w.min(h) / 1440.0).clamp(0.7, 1.6)
}

/// Draw `view` on `canvas`, a `w` by `h` (logical) output's buffer at
/// `scale` buffer pixels each, four bytes a pixel (XRGB).
pub fn draw(
    canvas: &mut [u8],
    (w, h): (u32, u32),
    scale: u32,
    view: &View,
    detail: Detail,
) -> Result<()> {
    canvas.fill(0);
    if detail == Detail::Black {
        return Ok(());
    }
    let size = BufferSize::of((w, h), scale).context("the output is too large")?;
    let BufferSize { width, height, stride, bytes } = size;
    let wants = Format::Rgb24
        .stride_for_width(u32::try_from(width)?)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    ensure!(stride == wants && canvas.len() >= bytes, "the buffer is too small");
    // SAFETY: the canvas is at least stride * height bytes, shared memory cairo
    // only touches through this surface, which is finished before the borrow
    // of `canvas` ends.
    let surface = unsafe {
        ImageSurface::create_for_data_unsafe(
            canvas.as_mut_ptr(),
            Format::Rgb24,
            width,
            height,
            stride,
        )
    }
    .context("a cairo surface")?;
    let drawn = Context::new(&surface).map_err(Into::into).and_then(|cr| {
        cr.scale(scale as f64, scale as f64);
        group(&cr, (w as f64, h as f64), view, detail == Detail::Full)
    });
    surface.finish();
    drawn
}

fn color(cr: &Context, c: Color, alpha: f64) {
    cr.set_source_rgba(c.0, c.1, c.2, alpha);
}

fn group(cr: &Context, (w, h): (f64, f64), view: &View, text: bool) -> Result<()> {
    let u = unit(w, h);
    let (dx, dy) = drift(view.minute, w, h);
    cr.translate(w / 2.0 + dx, h / 2.0 + dy);
    cr.scale(u, u);
    // From here the origin is the group's middle, in units of `u`.
    if text {
        color(cr, SNOW, 0.42);
        let (hour, minute) = view.time;
        line(cr, &format!("{hour:02}:{minute:02}"), 104.0, -200.0, 1)?;
        color(cr, SNOW, 0.28);
        line(cr, &view.date, 21.0, -66.0, 1)?;
    } else {
        color(cr, SNOW, 0.42);
        segments(cr, view.time, -180.0)?;
    }
    pill(cr, view, text)
}

fn pill(cr: &Context, view: &View, text: bool) -> Result<()> {
    let top = 0.0;
    let mid = top + PILL_H / 2.0;
    let checking = view.status == Status::Checking;
    let (edge, strength) = match view.status {
        Status::Failed => (RED, 0.9),
        Status::Checking => (FROST, 0.9),
        Status::Idle if view.typed > 0 => (FROST, 0.75),
        Status::Idle => (SLATE, 0.8),
    };
    rounded(cr, -PILL_W / 2.0, top, PILL_W, PILL_H);
    color(cr, SLATE, 0.10);
    cr.fill_preserve()?;
    color(cr, edge, strength);
    cr.set_line_width(2.0);
    cr.stroke()?;

    if checking && text {
        color(cr, FROST, 0.8);
        line(cr, "Checking...", 17.0, mid - 12.0, 1)?;
    } else if checking || view.typed > 0 {
        let n = if checking { 3 } else { view.typed.min(DOTS) };
        let gap = 14.0;
        color(cr, if checking { FROST } else { SNOW }, 0.75);
        for i in 0..n {
            let x = (i as f64 - (n - 1) as f64 / 2.0) * gap;
            cr.arc(x, mid, 3.6, 0.0, TAU);
            cr.fill()?;
        }
    } else if text {
        color(cr, SNOW, 0.28);
        line(cr, "Password", 17.0, mid - 12.0, 1)?;
    }

    let mut below = top + PILL_H + 14.0;
    if view.caps {
        let (bw, bh) = (112.0, 26.0);
        rounded(cr, -bw / 2.0, below, bw, bh);
        color(cr, AMBER, 0.8);
        cr.set_line_width(1.5);
        cr.stroke()?;
        if text {
            line(cr, "CAPS LOCK", 13.0, below + 4.0, 1)?;
        }
        below += bh + 12.0;
    }
    if text && !view.note.is_empty() {
        // While it checks, the note is what to do, not what went wrong.
        color(cr, if checking { FROST } else { RED }, 0.9);
        line(cr, &view.note, 16.0, below, 4)?;
    }
    Ok(())
}

/// A rectangle with round ends as the current path.
fn rounded(cr: &Context, x: f64, y: f64, w: f64, h: f64) {
    let r = h / 2.0;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, PI / 2.0);
    cr.arc(x + r, y + r, r, PI / 2.0, PI * 1.5);
    cr.close_path();
}

/// Centered text with its top at `y`, cut short past `lines` lines. Plain
/// text: what PAM says is never read as markup.
fn line(cr: &Context, text: &str, size: f64, y: f64, lines: i32) -> Result<()> {
    let layout = pangocairo::functions::create_layout(cr);
    let mut font = pango::FontDescription::from_string(FONT);
    font.set_absolute_size(size * pango::SCALE as f64);
    layout.set_font_description(Some(&font));
    layout.set_width((GROUP_W * pango::SCALE as f64) as i32);
    layout.set_alignment(pango::Alignment::Center);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    // Negative: a number of lines for each paragraph, not a height.
    layout.set_height(-lines);
    layout.set_text(text);
    cr.move_to(-GROUP_W / 2.0, y);
    pangocairo::functions::show_layout(cr, &layout);
    cr.status().context("drawing text")
}

/// The clock out of bars, as on a station's old display.
fn segments(cr: &Context, (hour, minute): (u32, u32), top: f64) -> Result<()> {
    // Bits 0 to 6: top, upper right, lower right, bottom, lower left, upper
    // left, middle.
    const LIT: [u8; 10] = [0x3F, 0x06, 0x5B, 0x4F, 0x66, 0x6D, 0x7D, 0x07, 0x7F, 0x6F];
    let (w, half, t) = (38.0, 38.0, 7.0);
    let bars = [
        (0.0, 0.0, w, t),
        (w - t, 0.0, t, half),
        (w - t, half, t, half),
        (0.0, 2.0 * half - t, w, t),
        (0.0, half, t, half),
        (0.0, 0.0, t, half),
        (0.0, half - t / 2.0, w, t),
    ];
    let digits = [hour / 10, hour % 10, minute / 10, minute % 10];
    for (digit, left) in digits.into_iter().zip([-124.0, -70.0, 32.0, 86.0]) {
        let lit = LIT.get(digit as usize).copied().unwrap_or(0);
        for (bit, (x, y, bw, bh)) in bars.into_iter().enumerate() {
            if lit & (1 << bit) != 0 {
                cr.rectangle(left + x, top + y, bw, bh);
            }
        }
    }
    for y in [half * 0.6, half * 1.3] {
        cr.rectangle(-t / 2.0, top + y, t, t);
    }
    cr.fill().context("drawing the clock")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> View {
        View {
            time: (14, 5),
            date: "Saturday 26 December".into(),
            minute: 29_000_000,
            typed: 6,
            status: Status::Idle,
            caps: true,
            note: String::new(),
        }
    }

    fn picture(size: (u32, u32), scale: u32, view: &View, detail: Detail) -> Vec<u8> {
        let mut canvas = vec![0xAA; (size.0 * scale * size.1 * scale * 4) as usize];
        draw(&mut canvas, size, scale, view, detail).unwrap();
        canvas
    }

    fn lit(canvas: &[u8]) -> usize {
        canvas.as_chunks::<4>().0.iter().filter(|p| p[..3] != [0, 0, 0]).count()
    }

    #[test]
    fn the_drift_moves_every_minute_and_stays_on_the_output() {
        for (w, h) in [(2560.0, 1440.0), (1440.0, 2560.0), (640.0, 480.0), (200.0, 100.0)] {
            let u = unit(w, h);
            for minute in 0..5000 {
                let (dx, dy) = drift(minute, w, h);
                assert!(dx.abs() <= w * 0.06 + 1.0 && dy.abs() <= h * 0.06 + 1.0);
                if w >= GROUP_W * u && h >= GROUP_H * u {
                    assert!(dx.abs() + GROUP_W * u / 2.0 <= w / 2.0 + 1.0, "{w}x{h} {dx}");
                    assert!(dy.abs() + GROUP_H * u / 2.0 <= h / 2.0 + 1.0, "{w}x{h} {dy}");
                }
            }
        }
        let still =
            (0..5000).filter(|m| drift(*m, 2560.0, 1440.0) == drift(m + 1, 2560.0, 1440.0)).count();
        assert_eq!(still, 0);
    }

    #[test]
    fn almost_all_of_it_is_black() {
        assert_eq!(lit(&picture((640, 360), 1, &view(), Detail::Black)), 0);
        for scale in [1, 2] {
            let canvas = picture((1280, 720), scale, &view(), Detail::Shapes);
            let share = lit(&canvas) as f64 / (canvas.len() / 4) as f64;
            assert!(share > 0.0 && share < 0.03, "{share}");
        }
    }

    #[test]
    fn it_draws_without_text_in_every_state_and_at_any_size() {
        for status in [Status::Idle, Status::Checking, Status::Failed] {
            for typed in [0, 1, 400] {
                let v = View { status, typed, ..view() };
                assert!(lit(&picture((800, 600), 1, &v, Detail::Shapes)) > 0);
            }
        }
        picture((1, 1), 1, &view(), Detail::Shapes);
        let small = draw(&mut [0; 16], (100, 100), 1, &view(), Detail::Shapes);
        assert!(small.is_err(), "a buffer too small is refused, not overrun");
    }

    #[test]
    fn an_impossible_size_is_refused_not_wrapped() {
        let size = BufferSize::of((3840, 2160), 2).unwrap();
        assert_eq!((size.width, size.height, size.stride), (7680, 4320, 30720));
        assert_eq!(size.bytes, 7680 * 4320 * 4);
        assert!(BufferSize::of((15360, 8640), 1).is_some(), "16K");
        for (size, scale) in [
            ((u32::MAX, 1), 1),
            ((1, u32::MAX), 1),
            ((u32::MAX, u32::MAX), 8),
            // These wrap to something small.
            ((1 << 31, 1), 2),
            ((1 << 30, 1), 1),
            ((1 << 16, 1 << 16), 1),
            // Within an i32, but not once the pool doubles.
            ((16384, 16384), 1),
            ((20000, 20000), 1),
        ] {
            assert_eq!(BufferSize::of(size, scale), None, "{size:?} at {scale}");
            assert!(draw(&mut [0; 16], size, scale, &view(), Detail::Shapes).is_err());
        }
    }

    #[test]
    fn the_pool_never_grows_past_what_the_protocol_counts() {
        assert!(pool_takes(4096, MAX_BYTES));
        assert!(pool_takes(MAX_BYTES, MAX_BYTES));
        assert!(!pool_takes(1 << 30, 64), "doubling it is too much");
        assert!(!pool_takes((1 << 30) - 64, (1 << 30) + 64));
        assert!(!pool_takes(0, usize::MAX));
        assert!(!pool_takes(usize::MAX, 0));
    }
}
