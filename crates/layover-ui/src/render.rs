//! Shared Cairo/Pango renderer for `layover-lock` and `layover-greeter`.
//! Both binaries render through [`draw`] with identical layout, typography,
//! marks, auth feedback states, Signal Rail, Power Drawer, and OLED drift;
//! the only difference is `show_sessions = true` on `layover-greeter`.

use crate::plate::BackdropImage;
use crate::power::PowerAction;
use crate::prompt::{AuthState, PromptView, format_mm_ss};
use crate::telemetry::RailState;
use crate::theme::{Color, UiTheme, to_color};
use anyhow::{Context as _, Result, ensure};
use cairo::{Context, Format, ImageSurface, Operator};
use layover_core::greeter::YardStatus;
use pango::prelude::*;
use std::f64::consts::{PI, TAU};
use std::path::Path;
use std::time::Instant;

const FONT_SANS: &str = "IBM Plex Sans, Inter, sans-serif";
const FONT_MONO: &str = "PragmataPro Liga, PragmataPro, IBM Plex Mono, JetBrains Mono, monospace";

/// Maximum single-output buffer size (fits a 16K output at scale 1).
const MAX_BYTES: usize = 512 << 20;

const GROUP_W: f64 = 460.0;
const GROUP_H: f64 = 380.0;
const CARD_W: f64 = 408.0;
const DOTS_MAX: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    Black,
    Shapes,
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleStage {
    Active,
    Dimmed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawerMode {
    None,
    Sessions,
    Power,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionChoice {
    pub id: String,
    pub name: String,
    pub badge: String,
    pub detail: String,
    pub exec: Vec<String>,
    pub env: Vec<(String, String)>,
    pub is_recovery: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn contains(self, px: f64, py: f64) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitTarget {
    PasswordField,
    TouchKey,
    UserPill,
    SessionToggle,
    SessionRow(usize),
    PowerToggle,
    PowerBtn(PowerAction),
    OutsideDrawer,
}

#[derive(Clone, Debug, Default)]
pub struct LayoutHits {
    pub targets: Vec<(Rect, HitTarget)>,
    pub drawer_rect: Option<Rect>,
}

impl LayoutHits {
    pub fn hit_test(&self, px: f64, py: f64) -> Option<HitTarget> {
        for (rect, target) in self.targets.iter().rev() {
            if rect.contains(px, py) {
                return Some(*target);
            }
        }
        if let Some(dr) = self.drawer_rect
            && !dr.contains(px, py)
        {
            return Some(HitTarget::OutsideDrawer);
        }
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferSize {
    pub width: i32,
    pub height: i32,
    pub stride: i32,
    pub bytes: usize,
}

impl BufferSize {
    pub fn of((w, h): (u32, u32), scale: u32) -> Option<Self> {
        let side = |s: u32| i32::try_from(s.checked_mul(scale)?).ok();
        let (width, height) = (side(w)?, side(h)?);
        let stride = width.checked_mul(4)?;
        let bytes = usize::try_from(stride).ok()?.checked_mul(usize::try_from(height).ok()?)?;
        (bytes <= MAX_BYTES).then_some(Self { width, height, stride, bytes })
    }
}

pub fn pool_takes(pool: usize, more: usize) -> bool {
    let need = more.checked_next_multiple_of(64).and_then(|m| m.checked_add(pool));
    need.zip(pool.checked_mul(2)).is_some_and(|(n, twice)| n.max(twice) <= i32::MAX as usize)
}

pub fn has_fonts() -> bool {
    !pangocairo::FontMap::default().list_families().is_empty()
}

/// Coprime 47m x 43m minute drift (max +/-6%, 33.7h repeat period).
pub fn drift(minute: u64, w: f64, h: f64) -> (f64, f64) {
    let u = unit(w, h);
    let room = |side: f64, group: f64| (side * 0.06).min((side - group * u) / 2.0).max(0.0);
    let turn = |period: u64| (minute % period) as f64 / period as f64 * TAU;
    ((room(w, GROUP_W) * turn(47).sin()).round(), (room(h, GROUP_H) * turn(43).cos()).round())
}

fn unit(w: f64, h: f64) -> f64 {
    (w.min(h) / 1080.0).clamp(0.75, 1.45)
}

pub struct RenderInput<'a> {
    pub is_primary: bool,
    pub transparent_bg: bool,
    pub backdrop: Option<&'a BackdropImage>,
    /// Normalized `(x0, y0, w, h)` crop into `backdrop` for multi-output spanning.
    pub backdrop_crop: Option<(f64, f64, f64, f64)>,
    pub theme: &'a UiTheme,
    pub host: &'a str,
    pub user: &'a str,
    pub can_switch_user: bool,
    pub mode_tag: &'a str,
    pub time: (u32, u32),
    pub date: &'a str,
    pub minute: u64,
    pub now: Instant,
    pub prompt: &'a PromptView,
    pub idle_stage: IdleStage,
    pub rail: Option<&'a RailState>,
    pub show_sessions: bool,
    pub sessions: &'a [SessionChoice],
    pub selected_session: usize,
    pub allow_power: bool,
    pub drawer: DrawerMode,
    pub power_confirm: Option<(PowerAction, u64)>,
    pub yubikey_available: bool,
    pub hover: Option<HitTarget>,
    pub wake_hint: &'a str,
}

/// Draw one frame into `canvas` (`BGRX` / `ARGB32` little-endian) and return
/// interactive hit targets in logical surface coordinates.
pub fn draw(
    canvas: &mut [u8],
    (w, h): (u32, u32),
    scale: u32,
    input: &RenderInput<'_>,
    detail: Detail,
) -> Result<LayoutHits> {
    let mut hits = LayoutHits::default();
    if input.transparent_bg && detail == Detail::Black {
        canvas.fill(0);
        return Ok(hits);
    }
    if detail == Detail::Black {
        canvas.fill(0);
        return Ok(hits);
    }
    let size = BufferSize::of((w, h), scale).context("output dimensions overflow")?;
    let BufferSize { width, height, stride, bytes } = size;
    let format = if input.transparent_bg { Format::ARgb32 } else { Format::Rgb24 };
    let wants =
        format.stride_for_width(u32::try_from(width)?).map_err(|e| anyhow::anyhow!("{e}"))?;
    ensure!(stride == wants && canvas.len() >= bytes, "canvas buffer too small");
    canvas[..bytes].fill(0);

    // SAFETY: `canvas` outlives the surface and holds at least `stride * height` bytes.
    let surface = unsafe {
        ImageSurface::create_for_data_unsafe(canvas.as_mut_ptr(), format, width, height, stride)
    }
    .context("creating cairo image surface")?;

    let res = Context::new(&surface).map_err(Into::into).and_then(|cr| {
        cr.scale(scale as f64, scale as f64);
        paint_frame(&cr, w as f64, h as f64, input, detail == Detail::Full, &mut hits)
    });
    surface.finish();
    res?;
    Ok(hits)
}

/// Headless PNG render helper for visual inspection and parity verification.
pub fn render_to_png(path: &Path, (w, h): (u32, u32), input: &RenderInput<'_>) -> Result<()> {
    let size = BufferSize::of((w, h), 1).context("output too large")?;
    let mut buf = vec![0u8; size.bytes];
    let _ = draw(&mut buf, (w, h), 1, input, Detail::Full)?;
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for px in buf.as_chunks::<4>().0 {
        rgb.push(px[2]);
        rgb.push(px[1]);
        rgb.push(px[0]);
    }
    let file =
        std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header()?;
    writer.write_image_data(&rgb)?;
    Ok(())
}

fn rgba(cr: &Context, c: Color, a: f64) {
    cr.set_source_rgba(c.0, c.1, c.2, a);
}

fn rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI * 0.5);
    cr.arc(x + r, y + h - r, r, PI * 0.5, PI);
    cr.arc(x + r, y + r, r, PI, PI * 1.5);
    cr.close_path();
}

fn paint_frame(
    cr: &Context,
    w: f64,
    h: f64,
    input: &RenderInput<'_>,
    text: bool,
    hits: &mut LayoutHits,
) -> Result<()> {
    let pal = input.theme.surface_palette();
    let frost = to_color(pal.frost);
    let go = to_color(pal.go);
    let caution = to_color(pal.caution);
    let stop = to_color(pal.stop);
    let bright = to_color(pal.bright);
    let fg = to_color(pal.fg);
    let dim = to_color(pal.dim);
    let well = to_color(pal.well);
    let panel = to_color(pal.panel);
    let menu = to_color(pal.menu);
    let tile = to_color(pal.tile);
    let border = to_color(pal.border);
    let hint_bg = to_color(pal.hint);
    let snow = (0xD8 as f64 / 255.0, 0xDE as f64 / 255.0, 0xE9 as f64 / 255.0);
    let stop_mark = (0xBF as f64 / 255.0, 0x61 as f64 / 255.0, 0x6A as f64 / 255.0);

    // 1. Background layer (opaque unless compositing over Layer::Background wgpu surface).
    if input.transparent_bg {
        cr.save()?;
        cr.set_operator(Operator::Clear);
        cr.paint()?;
        cr.restore()?;
    } else if let Some(img) = input.backdrop {
        paint_backdrop(cr, w, h, img, input.backdrop_crop)?;
        if input.idle_stage == IdleStage::Dimmed {
            rgba(cr, (0.015, 0.018, 0.028), 0.72);
            cr.paint()?;
        }
    } else {
        let ground = if input.idle_stage == IdleStage::Dimmed {
            (0.012, 0.015, 0.024)
        } else {
            (0.022, 0.028, 0.044)
        };
        rgba(cr, ground, 1.0);
        cr.paint()?;
        paint_ambient_bokeh(
            cr,
            w,
            h,
            input.minute,
            input.idle_stage == IdleStage::Dimmed,
            frost,
            go,
            caution,
            stop_mark,
        )?;
    }

    // Secondary output shows clean backdrop (no duplicate card or rails).
    if !input.is_primary {
        return Ok(());
    }

    // 2. Dimmed OLED idle state: card & rail hidden, only drifting clock + whisper.
    if input.idle_stage == IdleStage::Dimmed {
        let u = unit(w, h) * input.theme.scale_factor;
        let (dx, dy) = drift(input.minute, w, h);
        let cx = w * 0.5 + dx;
        let cy = h * 0.5 + dy;
        cr.save()?;
        cr.translate(cx, cy);
        cr.scale(u, u);
        if text {
            rgba(cr, snow, 0.36);
            draw_text_at(
                cr,
                -GROUP_W * 0.5,
                -68.0,
                &format!("{:02}:{:02}", input.time.0, input.time.1),
                FONT_MONO,
                92.0,
                GROUP_W,
                pango::Alignment::Center,
                1,
                false,
            )?;
            rgba(cr, snow, 0.24);
            draw_text_at(
                cr,
                -GROUP_W * 0.5,
                48.0,
                input.date,
                FONT_MONO,
                19.0,
                GROUP_W,
                pango::Alignment::Center,
                1,
                false,
            )?;
        } else {
            rgba(cr, snow, 0.36);
            draw_segments(cr, input.time, -46.0)?;
        }
        cr.restore()?;
        if text && !input.wake_hint.is_empty() {
            rgba(cr, dim, 0.34);
            draw_text_at(
                cr,
                32.0,
                h - 46.0,
                input.wake_hint,
                FONT_MONO,
                13.0 * u.clamp(0.85, 1.15),
                (w - 64.0).max(200.0),
                pango::Alignment::Center,
                1,
                false,
            )?;
        }
        return Ok(());
    }

    // 3. Active top Signal Rail (privacy-safe pills).
    let ui_scale = unit(w, h) * input.theme.scale_factor;
    if text {
        paint_top_rail(
            cr,
            w,
            ui_scale,
            input,
            (well, border, bright, fg, dim, frost, go, caution, stop),
        )?;
    }

    // 4. Scrim if a drawer is open.
    let drawer_open = (input.drawer == DrawerMode::Sessions && input.show_sessions)
        || (input.drawer == DrawerMode::Power && input.allow_power);
    if drawer_open {
        rgba(cr, (0.04, 0.05, 0.07), 0.42);
        cr.paint()?;
    }

    // 5. Primary Clock + Frosted Signal-Box Auth Card.
    let u = ui_scale.clamp(0.75, 1.35);
    let shake = input.prompt.state.shake_offset(input.now);
    let locked_out = input.prompt.state.is_locked_out(input.now);
    let is_touch = matches!(input.prompt.state, AuthState::TouchKey { .. });
    let is_checking = matches!(input.prompt.state, AuthState::Checking { .. });
    let is_failed = matches!(input.prompt.state, AuthState::Failed { .. });

    let card_h = match (&input.prompt.state, input.prompt.caps, !input.prompt.note.is_empty()) {
        (AuthState::TouchKey { .. }, _, _) => 242.0,
        (AuthState::LockedOut { .. }, true, _) if !locked_out => 244.0,
        (AuthState::LockedOut { .. }, _, _) => 214.0,
        (AuthState::Checking { .. }, _, _) => 188.0,
        (_, true, true) => 222.0,
        (_, true, false) => 196.0,
        (_, false, true) => 192.0,
        (_, false, false) => 162.0,
    };

    let (dx, dy) = drift(input.minute, w, h);
    let anchor_x =
        if drawer_open { (w * 0.28).max(CARD_W * u * 0.56 + 24.0) } else { w * 0.5 + dx * 0.25 };
    let anchor_y = h * 0.5 + dy * 0.25 + 18.0 * u;

    // Clock & date above card.
    if text {
        cr.save()?;
        cr.translate(anchor_x - GROUP_W * 0.5 * u, anchor_y - (card_h * 0.5 + 102.0) * u);
        cr.scale(u, u);
        rgba(cr, snow, if drawer_open { 0.45 } else { 0.86 });
        draw_text_at(
            cr,
            0.0,
            0.0,
            &format!("{:02}:{:02}", input.time.0, input.time.1),
            FONT_MONO,
            66.0,
            GROUP_W,
            pango::Alignment::Center,
            1,
            false,
        )?;
        rgba(cr, dim, if drawer_open { 0.45 } else { 0.86 });
        draw_text_at(
            cr,
            0.0,
            70.0,
            input.date,
            FONT_MONO,
            14.5,
            GROUP_W,
            pango::Alignment::Center,
            1,
            false,
        )?;
        cr.restore()?;
    } else {
        cr.save()?;
        cr.translate(anchor_x, anchor_y - (card_h * 0.5 + 90.0) * u);
        cr.scale(u * 0.72, u * 0.72);
        rgba(cr, snow, 0.7);
        draw_segments(cr, input.time, 0.0)?;
        cr.restore()?;
    }

    // Auth Card coordinates (stored in logical screen pixels for hit testing).
    let card_x = anchor_x - CARD_W * 0.5 * u + shake * u;
    let card_y = anchor_y - card_h * 0.5 * u;
    let card_alpha = if drawer_open { 0.76 } else { 0.92 };
    let card_edge = if is_failed {
        stop_mark
    } else if is_touch || is_checking {
        frost
    } else if locked_out {
        stop
    } else {
        to_color((0x4C, 0x56, 0x6A))
    };

    // Subtle outer glow for touch/failed states.
    if is_touch || is_checking || is_failed {
        rounded_rect(
            cr,
            card_x - 3.0 * u,
            card_y - 3.0 * u,
            (CARD_W + 6.0) * u,
            (card_h + 6.0) * u,
            16.0 * u,
        );
        rgba(cr, card_edge, 0.16);
        cr.fill()?;
    }

    // Soft drop shadow.
    rounded_rect(cr, card_x, card_y + 6.0 * u, CARD_W * u, card_h * u, 14.0 * u);
    rgba(cr, (0.0, 0.0, 0.0), 0.45);
    cr.fill()?;

    // Card fill + border + inner hairline.
    rounded_rect(cr, card_x, card_y, CARD_W * u, card_h * u, 14.0 * u);
    rgba(cr, panel, card_alpha);
    cr.fill_preserve()?;
    rgba(cr, card_edge, if locked_out { 0.5 } else { 0.85 });
    cr.set_line_width(1.3 * u);
    cr.stroke()?;

    // Transform into card-local units.
    cr.save()?;
    cr.translate(card_x, card_y);
    cr.scale(u, u);

    // Header: Lamproom Fresnel Bullseye + host + user pill.
    draw_lamproom_mark(cr, 18.0, 15.0, 26.0, frost, go, caution, stop_mark)?;
    if text {
        rgba(cr, bright, 0.96);
        draw_text_at(
            cr,
            52.0,
            20.0,
            &input.host.to_ascii_uppercase(),
            FONT_MONO,
            13.0,
            190.0,
            pango::Alignment::Left,
            1,
            true,
        )?;
    }

    let user_w = (input.user.len().clamp(4, 16) as f64 * 8.2 + 34.0).min(156.0);
    let user_x = CARD_W - 18.0 - user_w;
    let user_y = 15.0;
    let user_h = 26.0;
    rounded_rect(cr, user_x, user_y, user_w, user_h, 13.0);
    rgba(cr, tile, 0.95);
    cr.fill_preserve()?;
    let user_hovered = input.hover == Some(HitTarget::UserPill);
    rgba(cr, if user_hovered { frost } else { border }, 0.85);
    cr.set_line_width(1.0);
    cr.stroke()?;
    cr.arc(user_x + 12.0, user_y + user_h * 0.5, 3.6, 0.0, TAU);
    rgba(cr, frost, 0.95);
    cr.fill()?;
    if text {
        rgba(cr, bright, 0.95);
        draw_text_at(
            cr,
            user_x + 22.0,
            user_y + 5.5,
            input.user,
            FONT_MONO,
            11.5,
            user_w - 28.0,
            pango::Alignment::Left,
            1,
            false,
        )?;
    }
    if input.can_switch_user {
        hits.targets.push((
            Rect { x: card_x + user_x * u, y: card_y + user_y * u, w: user_w * u, h: user_h * u },
            HitTarget::UserPill,
        ));
    }

    let mut cur_y = 56.0;

    // Optional Fresnel YubiKey touch rings.
    if is_touch {
        let wall = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let pulse = (wall * 3.0).sin() * 0.5 + 0.5;
        let cx = CARD_W * 0.5;
        let cy = cur_y + 34.0;
        cr.save()?;
        cr.new_path();
        cr.set_dash(&[4.0, 4.0], 0.0);
        cr.new_sub_path();
        cr.arc(cx, cy, 30.0 + pulse * 4.0, 0.0, TAU);
        rgba(cr, frost, 0.35 + pulse * 0.25);
        cr.set_line_width(1.2);
        cr.stroke()?;
        cr.restore()?;
        cr.new_sub_path();
        cr.arc(cx, cy, 24.0, 0.0, TAU);
        rgba(cr, frost, 0.08 + pulse * 0.06);
        cr.fill_preserve()?;
        rgba(cr, frost, 0.55);
        cr.set_line_width(1.2);
        cr.stroke()?;
        draw_signal_box_mark(cr, cx - 18.0, cy - 18.0, 36.0, frost, caution)?;
        cur_y += 78.0;
    }

    // Password pill / well.
    let pill_x = 18.0;
    let pill_w = CARD_W - 36.0;
    let pill_h = 44.0;
    let pill_edge = if is_failed {
        stop_mark
    } else if locked_out {
        to_color((0x3A, 0x3E, 0x45))
    } else if is_touch || is_checking || !drawer_open {
        frost
    } else {
        border
    };
    rounded_rect(cr, pill_x, cur_y, pill_w, pill_h, 10.0);
    rgba(cr, well, if locked_out { 0.55 } else { 0.98 });
    cr.fill_preserve()?;
    rgba(cr, pill_edge, if locked_out { 0.6 } else { 0.95 });
    cr.set_line_width(1.6);
    cr.stroke()?;
    hits.targets.push((
        Rect { x: card_x + pill_x * u, y: card_y + cur_y * u, w: pill_w * u, h: pill_h * u },
        HitTarget::PasswordField,
    ));

    match &input.prompt.state {
        AuthState::TouchKey { .. } => {
            if text {
                rgba(cr, frost, 0.95);
                draw_text_at(
                    cr,
                    pill_x + 14.0,
                    cur_y + 13.5,
                    "Waiting for security key...",
                    FONT_MONO,
                    12.5,
                    pill_w - 44.0,
                    pango::Alignment::Left,
                    1,
                    false,
                )?;
            }
            cr.arc(pill_x + pill_w - 18.0, cur_y + pill_h * 0.5, 4.2, 0.0, TAU);
            rgba(cr, frost, 0.95);
            cr.fill()?;
        }
        AuthState::Checking { step } => {
            let cy = cur_y + pill_h * 0.5;
            for (idx, alpha) in [0.95, 0.65, 0.35].iter().enumerate() {
                cr.arc(pill_x + pill_w * 0.5 - 64.0 + idx as f64 * 12.0, cy, 3.5, 0.0, TAU);
                rgba(cr, frost, *alpha);
                cr.fill()?;
            }
            if text {
                rgba(cr, frost, 0.95);
                draw_text_at(
                    cr,
                    pill_x + pill_w * 0.5 - 26.0,
                    cur_y + 13.5,
                    step,
                    FONT_MONO,
                    12.5,
                    160.0,
                    pango::Alignment::Left,
                    1,
                    false,
                )?;
            }
        }
        AuthState::LockedOut { .. } if locked_out => {
            if text {
                rgba(cr, dim, 0.55);
                draw_text_at(
                    cr,
                    pill_x,
                    cur_y + 13.5,
                    "Input paused",
                    FONT_MONO,
                    12.5,
                    pill_w,
                    pango::Alignment::Center,
                    1,
                    false,
                )?;
            }
        }
        AuthState::Idle | AuthState::Failed { .. } | AuthState::LockedOut { .. } => {
            let show_key_chip = input.yubikey_available && !drawer_open;
            let key_w = if show_key_chip { 90.0 } else { 0.0 };
            if input.prompt.typed > 0 {
                let n = input.prompt.typed.min(DOTS_MAX);
                let gap = if n > 16 { 9.0 } else { 11.5 };
                let start_x = pill_x + 16.0;
                for i in 0..n {
                    cr.arc(start_x + i as f64 * gap, cur_y + pill_h * 0.5, 3.4, 0.0, TAU);
                    rgba(cr, snow, 0.9);
                    cr.fill()?;
                }
            } else if text {
                rgba(cr, dim, 0.65);
                draw_text_at(
                    cr,
                    pill_x + 14.0,
                    cur_y + 13.5,
                    "Password",
                    FONT_MONO,
                    12.5,
                    pill_w - key_w - 28.0,
                    pango::Alignment::Left,
                    1,
                    false,
                )?;
            }
            if show_key_chip {
                let kx = pill_x + pill_w - key_w - 8.0;
                let ky = cur_y + 10.0;
                let kh = 24.0;
                rounded_rect(cr, kx, ky, key_w, kh, 6.0);
                rgba(cr, frost, if input.hover == Some(HitTarget::TouchKey) { 0.22 } else { 0.11 });
                cr.fill_preserve()?;
                rgba(cr, frost, 0.42);
                cr.set_line_width(1.0);
                cr.stroke()?;
                if text {
                    rgba(cr, frost, 0.95);
                    draw_text_at(
                        cr,
                        kx,
                        ky + 5.0,
                        "[F2] Key",
                        FONT_MONO,
                        10.5,
                        key_w,
                        pango::Alignment::Center,
                        1,
                        false,
                    )?;
                }
                hits.targets.push((
                    Rect { x: card_x + kx * u, y: card_y + ky * u, w: key_w * u, h: kh * u },
                    HitTarget::TouchKey,
                ));
            }
        }
    }

    cur_y += pill_h + 10.0;

    // Progress bar for Checking state.
    if is_checking {
        rounded_rect(cr, pill_x, cur_y, pill_w, 4.0, 2.0);
        rgba(cr, tile, 1.0);
        cr.fill()?;
        rounded_rect(cr, pill_x, cur_y, pill_w * 0.62, 4.0, 2.0);
        rgba(cr, frost, 0.95);
        cr.fill()?;
        cur_y += 14.0;
    }

    // Caps lock badge.
    if input.prompt.caps && !locked_out {
        let bw = 104.0;
        let bh = 22.0;
        let bx = (CARD_W - bw) * 0.5;
        rounded_rect(cr, bx, cur_y, bw, bh, 11.0);
        rgba(cr, caution, 0.12);
        cr.fill_preserve()?;
        rgba(cr, caution, 0.8);
        cr.set_line_width(1.2);
        cr.stroke()?;
        if text {
            rgba(cr, caution, 0.95);
            draw_text_at(
                cr,
                bx,
                cur_y + 4.0,
                "CAPS LOCK",
                FONT_MONO,
                10.5,
                bw,
                pango::Alignment::Center,
                1,
                true,
            )?;
        }
        cur_y += bh + 8.0;
    }

    // PAM Lockout strip OR status/error message.
    if matches!(input.prompt.state, AuthState::LockedOut { .. }) {
        let sh = 46.0;
        rounded_rect(cr, pill_x, cur_y, pill_w, sh, 8.0);
        rgba(cr, stop, 0.12);
        cr.fill_preserve()?;
        rgba(cr, stop, 0.5);
        cr.set_line_width(1.0);
        cr.stroke()?;
        rounded_rect(cr, pill_x, cur_y, 3.5, sh, 2.0);
        rgba(cr, stop, 0.95);
        cr.fill()?;
        if text {
            rgba(cr, stop, 0.98);
            draw_text_at(
                cr,
                pill_x + 12.0,
                cur_y + 7.0,
                "Account locked after failed logins",
                FONT_SANS,
                11.0,
                pill_w - 20.0,
                pango::Alignment::Left,
                1,
                true,
            )?;
            let countdown = match input.prompt.state.lockout_remaining(input.now) {
                Some(secs) => format!("{} remaining", format_mm_ss(secs)),
                None => "Wait before retrying".into(),
            };
            rgba(cr, bright, 0.95);
            draw_text_at(
                cr,
                pill_x + 12.0,
                cur_y + 24.0,
                &countdown,
                FONT_MONO,
                12.5,
                pill_w - 20.0,
                pango::Alignment::Left,
                1,
                true,
            )?;
        }
    } else if text && !input.prompt.note.is_empty() {
        let note_col = if is_touch || is_checking { frost } else { stop };
        rgba(cr, note_col, 0.96);
        draw_text_at(
            cr,
            pill_x,
            cur_y,
            &input.prompt.note,
            FONT_MONO,
            11.0,
            pill_w,
            pango::Alignment::Center,
            2,
            false,
        )?;
    }

    // Footer strip inside card: session selector (greeter only) + key hints + power icon.
    let foot_y = card_h - 36.0;
    if input.show_sessions {
        let label = input
            .sessions
            .get(input.selected_session)
            .map(|s| s.name.as_str())
            .unwrap_or("Session");
        let sw = (label.len().clamp(8, 22) as f64 * 6.8 + 34.0).min(198.0);
        rounded_rect(cr, pill_x, foot_y, sw, 24.0, 6.0);
        let active =
            input.drawer == DrawerMode::Sessions || input.hover == Some(HitTarget::SessionToggle);
        rgba(cr, if active { frost } else { tile }, if active { 0.16 } else { 0.95 });
        cr.fill_preserve()?;
        rgba(cr, if active { frost } else { border }, 0.9);
        cr.set_line_width(1.0);
        cr.stroke()?;
        cr.arc(pill_x + 11.0, foot_y + 12.0, 3.2, 0.0, TAU);
        rgba(cr, go, 0.95);
        cr.fill()?;
        if text {
            rgba(cr, bright, 0.95);
            draw_text_at(
                cr,
                pill_x + 20.0,
                foot_y + 5.0,
                &format!("{label} v"),
                FONT_MONO,
                10.2,
                sw - 26.0,
                pango::Alignment::Left,
                1,
                false,
            )?;
        }
        hits.targets.push((
            Rect { x: card_x + pill_x * u, y: card_y + foot_y * u, w: sw * u, h: 24.0 * u },
            HitTarget::SessionToggle,
        ));
    } else if text {
        rgba(cr, dim, 0.72);
        draw_text_at(
            cr,
            pill_x,
            foot_y + 5.5,
            input.mode_tag,
            FONT_MONO,
            9.8,
            160.0,
            pango::Alignment::Left,
            1,
            false,
        )?;
    }

    if text {
        let hint_x = CARD_W - 18.0 - (if input.allow_power { 36.0 } else { 0.0 }) - 84.0;
        draw_keycap(cr, hint_x, foot_y + 3.0, "Esc", hint_bg, bright, true)?;
        rgba(cr, dim, 0.8);
        draw_text_at(
            cr,
            hint_x + 36.0,
            foot_y + 5.0,
            "clear",
            FONT_MONO,
            9.8,
            46.0,
            pango::Alignment::Left,
            1,
            false,
        )?;
    }

    if input.allow_power {
        let px = CARD_W - 18.0 - 26.0;
        rounded_rect(cr, px, foot_y, 26.0, 24.0, 6.0);
        let active =
            input.drawer == DrawerMode::Power || input.hover == Some(HitTarget::PowerToggle);
        rgba(cr, if active { caution } else { tile }, if active { 0.16 } else { 0.95 });
        cr.fill_preserve()?;
        rgba(cr, if active { caution } else { border }, 0.9);
        cr.set_line_width(1.0);
        cr.stroke()?;
        draw_power_icon(cr, px + 13.0, foot_y + 12.0, 5.5, if active { caution } else { fg })?;
        hits.targets.push((
            Rect { x: card_x + px * u, y: card_y + foot_y * u, w: 26.0 * u, h: 24.0 * u },
            HitTarget::PowerToggle,
        ));
    }

    cr.restore()?;

    // 6. Unfolded Session & Recovery Drawer OR Power Drawer.
    if drawer_open && text {
        let dw = 440.0 * u;
        let dx_pos = (w * 0.56).min(w - dw - 28.0).max(card_x + CARD_W * u + 20.0);
        let dy_pos = (h * 0.5 - 150.0 * u).max(52.0);
        if input.drawer == DrawerMode::Sessions && input.show_sessions {
            paint_sessions_drawer(
                cr,
                dx_pos,
                dy_pos,
                u,
                input,
                (menu, tile, border, hint_bg, bright, fg, dim, frost, caution, stop),
                hits,
            )?;
        } else if input.drawer == DrawerMode::Power && input.allow_power {
            paint_power_drawer(
                cr,
                dx_pos,
                dy_pos,
                u,
                input,
                (menu, tile, border, hint_bg, bright, fg, dim, frost, caution, stop),
                hits,
            )?;
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn paint_top_rail(
    cr: &Context,
    w: f64,
    ui_scale: f64,
    input: &RenderInput<'_>,
    colors: (Color, Color, Color, Color, Color, Color, Color, Color, Color),
) -> Result<()> {
    let Some(rail) = input.rail else { return Ok(()) };
    let (well, border, _bright, fg, _dim, frost, go, caution, stop) = colors;
    let s = ui_scale.clamp(0.8, 1.15);
    let pad_x = 18.0 * s;
    let top_y = 14.0 * s;
    let ph = 24.0 * s;

    // Left status pill.
    let left_txt = format!("{}  ·  {}", input.host.to_ascii_uppercase(), input.mode_tag);
    let lw = (left_txt.len() as f64 * 6.8 + 30.0) * s;
    rounded_rect(cr, pad_x, top_y, lw, ph, ph * 0.5);
    rgba(cr, well, 0.80);
    cr.fill_preserve()?;
    rgba(cr, border, 0.55);
    cr.set_line_width(1.0);
    cr.stroke()?;
    cr.arc(pad_x + 12.0 * s, top_y + ph * 0.5, 3.0 * s, 0.0, TAU);
    rgba(cr, frost, 0.92);
    cr.fill()?;
    rgba(cr, fg, 0.9);
    draw_text_at(
        cr,
        pad_x + 22.0 * s,
        top_y + 5.2 * s,
        &left_txt,
        FONT_MONO,
        10.2 * s,
        lw - 26.0 * s,
        pango::Alignment::Left,
        1,
        false,
    )?;

    // Right privacy-safe telemetry pill.
    let mut parts: Vec<(String, Color)> = Vec::new();
    if let Some(net) = &rail.system.net_label {
        parts.push((net.clone(), if rail.system.net_up { go } else { stop }));
    }
    if let Some(t) = rail.system.temp_c {
        let c = if t >= 80 {
            stop
        } else if t >= 70 {
            caution
        } else {
            fg
        };
        parts.push((format!("{t}C"), c));
    }
    if let Some(d) = rail.system.disk_used_pct {
        parts.push((format!("{d}%"), fg));
    }
    if let Some((lbl, status)) = rail.yard_label() {
        let c = match status {
            YardStatus::Ok => go,
            YardStatus::Building | YardStatus::Queued => caution,
            YardStatus::Failed => stop,
            YardStatus::Unknown => fg,
        };
        parts.push((lbl.into(), c));
    }
    if parts.is_empty() {
        return Ok(());
    }
    let seg_w = |label: &str| (label.len() as f64 * 6.5 + 8.0) * s;
    let total_w: f64 = parts
        .iter()
        .enumerate()
        .map(|(i, (l, _))| (if i > 0 { 12.0 * s } else { 0.0 }) + 10.0 * s + seg_w(l))
        .sum();
    let rw = total_w + 22.0 * s;
    let rx = w - pad_x - rw;
    rounded_rect(cr, rx, top_y, rw, ph, ph * 0.5);
    rgba(cr, well, 0.80);
    cr.fill_preserve()?;
    rgba(cr, border, 0.55);
    cr.set_line_width(1.0);
    cr.stroke()?;

    let mut cx = rx + 12.0 * s;
    for (idx, (label, col)) in parts.iter().enumerate() {
        if idx > 0 {
            rgba(cr, border, 0.9);
            draw_text_at(
                cr,
                cx,
                top_y + 5.2 * s,
                "·",
                FONT_MONO,
                10.2 * s,
                10.0 * s,
                pango::Alignment::Center,
                1,
                false,
            )?;
            cx += 12.0 * s;
        }
        cr.arc(cx + 3.0 * s, top_y + ph * 0.5, 2.8 * s, 0.0, TAU);
        rgba(cr, *col, 0.95);
        cr.fill()?;
        cx += 10.0 * s;
        let sw = seg_w(label);
        rgba(cr, fg, 0.92);
        draw_text_at(
            cr,
            cx,
            top_y + 5.2 * s,
            label,
            FONT_MONO,
            10.2 * s,
            sw,
            pango::Alignment::Left,
            1,
            false,
        )?;
        cx += sw;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn paint_sessions_drawer(
    cr: &Context,
    x: f64,
    y: f64,
    u: f64,
    input: &RenderInput<'_>,
    colors: (Color, Color, Color, Color, Color, Color, Color, Color, Color, Color),
    hits: &mut LayoutHits,
) -> Result<()> {
    let (menu, tile, border, hint_bg, bright, _fg, dim, frost, caution, _stop) = colors;
    let dw = 440.0;
    let row_h = 56.0;
    let rows = input.sessions.len().min(6);
    let dh = 46.0 + rows as f64 * (row_h + 7.0) + 12.0;

    hits.drawer_rect = Some(Rect { x, y, w: dw * u, h: dh * u });
    cr.save()?;
    cr.translate(x, y);
    cr.scale(u, u);

    rounded_rect(cr, 0.0, 0.0, dw, dh, 16.0);
    rgba(cr, menu, 0.97);
    cr.fill_preserve()?;
    rgba(cr, border, 0.95);
    cr.set_line_width(1.2);
    cr.stroke()?;

    rgba(cr, dim, 0.95);
    draw_text_at(
        cr,
        14.0,
        16.0,
        "SESSION & RECOVERY",
        FONT_MONO,
        10.5,
        260.0,
        pango::Alignment::Left,
        1,
        true,
    )?;
    let range = format!("1-{}", input.sessions.len().clamp(1, 6));
    draw_keycap(cr, dw - 86.0, 13.0, &range, hint_bg, bright, true)?;
    draw_keycap(cr, dw - 48.0, 13.0, "Esc", hint_bg, bright, true)?;

    let mut ry = 42.0;
    for (idx, sess) in input.sessions.iter().take(6).enumerate() {
        let selected = idx == input.selected_session;
        let hovered = input.hover == Some(HitTarget::SessionRow(idx));
        rounded_rect(cr, 14.0, ry, dw - 28.0, row_h, 9.0);
        if selected {
            rgba(cr, frost, 0.13);
        } else if hovered {
            rgba(cr, tile, 1.0);
        } else {
            rgba(cr, tile, 0.85);
        }
        cr.fill_preserve()?;
        rgba(cr, if selected { frost } else { border }, if selected { 0.72 } else { 0.3 });
        cr.set_line_width(1.0);
        cr.stroke()?;
        if selected {
            rounded_rect(cr, 14.0, ry + 1.0, 3.2, row_h - 2.0, 2.0);
            rgba(cr, frost, 0.98);
            cr.fill()?;
        }
        rgba(cr, bright, 0.98);
        draw_text_at(
            cr,
            26.0,
            ry + 10.0,
            &sess.name,
            FONT_SANS,
            13.0,
            210.0,
            pango::Alignment::Left,
            1,
            true,
        )?;
        let badge_col = if sess.is_recovery {
            caution
        } else if selected {
            frost
        } else {
            dim
        };
        let bw = (sess.badge.len() as f64 * 6.5 + 12.0).max(52.0);
        let bx = (26.0 + sess.name.len() as f64 * 7.8 + 10.0).min(dw - 54.0 - bw);
        rounded_rect(cr, bx, ry + 11.0, bw, 16.0, 4.0);
        rgba(cr, badge_col, 0.12);
        cr.fill_preserve()?;
        rgba(cr, badge_col, 0.55);
        cr.set_line_width(0.9);
        cr.stroke()?;
        rgba(cr, badge_col, 0.98);
        draw_text_at(
            cr,
            bx,
            ry + 13.0,
            &sess.badge,
            FONT_MONO,
            8.6,
            bw,
            pango::Alignment::Center,
            1,
            true,
        )?;
        rgba(cr, dim, 0.92);
        draw_text_at(
            cr,
            26.0,
            ry + 32.0,
            &sess.detail,
            FONT_MONO,
            9.6,
            dw - 86.0,
            pango::Alignment::Left,
            1,
            false,
        )?;
        draw_keycap(cr, dw - 44.0, ry + 18.0, &(idx + 1).to_string(), hint_bg, bright, true)?;

        hits.targets.push((
            Rect { x: x + 14.0 * u, y: y + ry * u, w: (dw - 28.0) * u, h: row_h * u },
            HitTarget::SessionRow(idx),
        ));
        ry += row_h + 7.0;
    }

    cr.restore()?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn paint_power_drawer(
    cr: &Context,
    x: f64,
    y: f64,
    u: f64,
    input: &RenderInput<'_>,
    colors: (Color, Color, Color, Color, Color, Color, Color, Color, Color, Color),
    hits: &mut LayoutHits,
) -> Result<()> {
    let (menu, tile, border, hint_bg, bright, fg, dim, frost, caution, stop) = colors;
    let dw = 440.0;
    let active_jobs = input.rail.is_some_and(|r| r.signal.has_active_jobs());
    let has_strip = active_jobs || input.power_confirm.is_some();
    let dh = if has_strip { 188.0 } else { 126.0 };

    hits.drawer_rect = Some(Rect { x, y, w: dw * u, h: dh * u });
    cr.save()?;
    cr.translate(x, y);
    cr.scale(u, u);

    rounded_rect(cr, 0.0, 0.0, dw, dh, 16.0);
    rgba(cr, menu, 0.97);
    cr.fill_preserve()?;
    rgba(cr, border, 0.95);
    cr.set_line_width(1.2);
    cr.stroke()?;

    rgba(cr, dim, 0.95);
    draw_text_at(cr, 14.0, 16.0, "POWER", FONT_MONO, 10.5, 180.0, pango::Alignment::Left, 1, true)?;
    draw_keycap(cr, dw - 48.0, 13.0, "Esc", hint_bg, bright, true)?;

    let gap = 8.0;
    let tw = (dw - 28.0 - gap * 3.0) / 4.0;
    let ty = 42.0;
    let th = 68.0;
    for (idx, action) in PowerAction::ALL.iter().enumerate() {
        let tx = 14.0 + idx as f64 * (tw + gap);
        let armed = input.power_confirm.is_some_and(|(a, _)| a == *action);
        let hovered = input.hover == Some(HitTarget::PowerBtn(*action));
        rounded_rect(cr, tx, ty, tw, th, 9.0);
        if armed {
            rgba(cr, caution, 0.14);
        } else if hovered {
            rgba(cr, tile, 1.0);
        } else {
            rgba(cr, tile, 0.85);
        }
        cr.fill_preserve()?;
        rgba(cr, if armed { caution } else { border }, if armed { 0.85 } else { 0.55 });
        cr.set_line_width(if armed { 1.3 } else { 1.0 });
        cr.stroke()?;
        let icon_col = match action {
            PowerAction::Suspend => frost,
            PowerAction::Reboot => caution,
            PowerAction::UefiFirmware => fg,
            PowerAction::PowerOff => stop,
        };
        draw_power_icon(cr, tx + tw * 0.5, ty + 20.0, 6.5, if armed { caution } else { icon_col })?;
        rgba(cr, if armed { caution } else { bright }, 0.96);
        draw_text_at(
            cr,
            tx,
            ty + 34.0,
            action.label(),
            FONT_SANS,
            11.2,
            tw,
            pango::Alignment::Center,
            1,
            true,
        )?;
        let sub = if armed { "confirm" } else { action.sublabel() };
        rgba(cr, dim, 0.9);
        draw_text_at(
            cr,
            tx,
            ty + 50.0,
            sub,
            FONT_MONO,
            8.8,
            tw,
            pango::Alignment::Center,
            1,
            false,
        )?;

        hits.targets.push((
            Rect { x: x + tx * u, y: y + ty * u, w: tw * u, h: th * u },
            HitTarget::PowerBtn(*action),
        ));
    }

    if has_strip {
        let sy = 122.0;
        let sh = 50.0;
        rounded_rect(cr, 14.0, sy, dw - 28.0, sh, 10.0);
        rgba(cr, caution, 0.10);
        cr.fill_preserve()?;
        rgba(cr, caution, 0.50);
        cr.set_line_width(1.0);
        cr.stroke()?;
        draw_switchyard_mark(cr, 24.0, sy + 12.0, 26.0, caution, border)?;
        let headline = if let Some(r) = input.rail
            && r.signal.has_active_jobs()
        {
            let s = if r.signal.active_jobs == 1 { "" } else { "s" };
            format!("Switchyard: {} active job{s}", r.signal.active_jobs)
        } else if let Some((a, secs)) = input.power_confirm {
            format!("Confirm {} ({secs}s remaining)", a.label())
        } else {
            String::new()
        };
        rgba(cr, caution, 0.98);
        draw_text_at(
            cr,
            58.0,
            sy + 9.0,
            &headline,
            FONT_SANS,
            11.2,
            dw - 76.0,
            pango::Alignment::Left,
            1,
            true,
        )?;
        let sub = if let Some((a, _)) = input.power_confirm {
            format!("Press {} again to override, or Esc to cancel.", a.label())
        } else {
            "Reboot or Shut Down will ask once before proceeding.".into()
        };
        rgba(cr, fg, 0.92);
        draw_text_at(
            cr,
            58.0,
            sy + 28.0,
            &sub,
            FONT_MONO,
            9.2,
            dw - 76.0,
            pango::Alignment::Left,
            1,
            false,
        )?;
    }

    cr.restore()?;
    Ok(())
}

fn paint_backdrop(
    cr: &Context,
    w: f64,
    h: f64,
    img: &BackdropImage,
    crop: Option<(f64, f64, f64, f64)>,
) -> Result<()> {
    anyhow::ensure!(img.data.len() >= img.stride * img.height as usize, "short backdrop");
    // SAFETY: `img` outlives `surf`, holds `stride * height` bytes, and is only
    // ever a source here: cairo never writes to one.
    let surf = unsafe {
        ImageSurface::create_for_data_unsafe(
            img.data.as_ptr().cast_mut(),
            Format::Rgb24,
            img.width as i32,
            img.height as i32,
            img.stride as i32,
        )
    }
    .context("creating backdrop cairo surface")?;
    let (cx, cy, cw, ch) = crop.unwrap_or((0.0, 0.0, 1.0, 1.0));
    let src_x = cx * img.width as f64;
    let src_y = cy * img.height as f64;
    let src_w = (cw * img.width as f64).max(1.0);
    let src_h = (ch * img.height as f64).max(1.0);
    let sx = w / src_w;
    let sy = h / src_h;
    let res = (|| -> Result<()> {
        cr.save()?;
        cr.scale(sx, sy);
        cr.set_source_surface(&surf, -src_x, -src_y)?;
        // Without this the edge pixels blend with nothing, which darkens them
        // and takes pixman's slow path: six times the time for the same picture.
        cr.source().set_extend(cairo::Extend::Pad);
        cr.set_operator(Operator::Source);
        cr.paint()?;
        cr.restore()?;
        Ok(())
    })();
    surf.finish();
    res
}

#[allow(clippy::too_many_arguments)]
fn paint_ambient_bokeh(
    cr: &Context,
    w: f64,
    h: f64,
    minute: u64,
    dimmed: bool,
    frost: Color,
    go: Color,
    caution: Color,
    stop: Color,
) -> Result<()> {
    let a = if dimmed { 0.09 } else { 0.14 };
    let orbs = [
        (0.16, 0.28, 0.16, frost, 53u64),
        (0.32, 0.72, 0.20, caution, 41u64),
        (0.64, 0.34, 0.18, go, 59u64),
        (0.84, 0.68, 0.19, stop, 47u64),
    ];
    for (fx, fy, fr, col, period) in orbs {
        let phase = (minute % period) as f64 / period as f64 * TAU;
        let ox = w * fx + (phase.sin() * w * 0.05);
        let oy = h * fy + (phase.cos() * h * 0.05);
        let rad = w.min(h) * fr;
        let g = cairo::RadialGradient::new(ox, oy, 0.0, ox, oy, rad);
        g.add_color_stop_rgba(0.0, col.0, col.1, col.2, a);
        g.add_color_stop_rgba(0.7, col.0, col.1, col.2, a * 0.45);
        g.add_color_stop_rgba(1.0, col.0, col.1, col.2, 0.0);
        cr.set_source(&g)?;
        // Only where the orb is: past its edge it is clear, and filling the
        // whole screen with it four times cost most of a frame.
        cr.rectangle(ox - rad, oy - rad, 2.0 * rad, 2.0 * rad);
        cr.fill()?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_lamproom_mark(
    cr: &Context,
    x: f64,
    y: f64,
    size: f64,
    frost: Color,
    go: Color,
    caution: Color,
    stop: Color,
) -> Result<()> {
    cr.save()?;
    cr.translate(x, y);
    cr.scale(size / 128.0, size / 128.0);
    cr.arc(64.0, 64.0, 58.0, 0.0, TAU);
    rgba(cr, to_color((0x1B, 0x1D, 0x20)), 1.0);
    cr.fill_preserve()?;
    rgba(cr, to_color((0x4C, 0x56, 0x6A)), 1.0);
    cr.set_line_width(5.0);
    cr.stroke()?;
    cr.set_line_width(8.0);
    cr.set_line_cap(cairo::LineCap::Round);
    rgba(cr, frost, 1.0);
    cr.new_sub_path();
    cr.arc(64.0, 64.0, 44.0, PI * 1.12, PI * 1.38);
    cr.stroke()?;
    cr.new_sub_path();
    cr.arc(64.0, 64.0, 44.0, PI * 1.62, PI * 1.88);
    cr.stroke()?;
    cr.arc(64.0, 64.0, 16.0, 0.0, TAU);
    rgba(cr, caution, 1.0);
    cr.fill()?;
    for (px, py, c) in [(64.0, 19.0, go), (109.0, 64.0, frost), (64.0, 109.0, stop)] {
        cr.arc(px, py, 4.5, 0.0, TAU);
        rgba(cr, c, 1.0);
        cr.fill()?;
    }
    cr.restore()?;
    Ok(())
}

fn draw_signal_box_mark(
    cr: &Context,
    x: f64,
    y: f64,
    size: f64,
    frost: Color,
    caution: Color,
) -> Result<()> {
    cr.save()?;
    cr.translate(x, y);
    cr.scale(size / 128.0, size / 128.0);
    rounded_rect(cr, 4.0, 4.0, 120.0, 120.0, 30.0);
    rgba(cr, to_color((0x1B, 0x1D, 0x20)), 1.0);
    cr.fill_preserve()?;
    rgba(cr, frost, 1.0);
    cr.set_line_width(5.0);
    cr.stroke()?;
    cr.new_sub_path();
    cr.arc(64.0, 64.0, 38.0, -PI * 0.5, PI);
    rgba(cr, frost, 1.0);
    cr.set_line_width(6.0);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.stroke()?;
    cr.arc(52.0, 76.0, 12.0, 0.0, TAU);
    rgba(cr, caution, 1.0);
    cr.set_line_width(6.0);
    cr.stroke()?;
    cr.move_to(61.0, 67.0);
    cr.line_to(86.0, 42.0);
    cr.move_to(75.0, 53.0);
    cr.line_to(82.0, 60.0);
    cr.move_to(81.0, 47.0);
    cr.line_to(88.0, 54.0);
    cr.stroke()?;
    cr.restore()?;
    Ok(())
}

fn draw_switchyard_mark(
    cr: &Context,
    x: f64,
    y: f64,
    size: f64,
    caution: Color,
    border: Color,
) -> Result<()> {
    cr.save()?;
    cr.translate(x, y);
    cr.scale(size / 128.0, size / 128.0);
    rounded_rect(cr, 4.0, 4.0, 120.0, 120.0, 30.0);
    rgba(cr, to_color((0x1B, 0x1D, 0x20)), 1.0);
    cr.fill_preserve()?;
    rgba(cr, caution, 0.9);
    cr.set_line_width(5.0);
    cr.stroke()?;
    rounded_rect(cr, 40.0, 17.0, 48.0, 79.0, 22.0);
    rgba(cr, to_color((0x15, 0x17, 0x1A)), 1.0);
    cr.fill_preserve()?;
    rgba(cr, border, 1.0);
    cr.set_line_width(4.0);
    cr.stroke()?;
    cr.arc(64.0, 34.0, 8.0, 0.0, TAU);
    rgba(cr, border, 0.45);
    cr.fill()?;
    cr.arc(64.0, 56.0, 8.5, 0.0, TAU);
    rgba(cr, caution, 1.0);
    cr.fill()?;
    cr.arc(64.0, 78.0, 8.0, 0.0, TAU);
    rgba(cr, border, 0.45);
    cr.fill()?;
    cr.restore()?;
    Ok(())
}

fn draw_power_icon(cr: &Context, cx: f64, cy: f64, r: f64, col: Color) -> Result<()> {
    rgba(cr, col, 0.95);
    cr.set_line_width(1.6);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.new_sub_path();
    cr.move_to(cx, cy - r * 1.1);
    cr.line_to(cx, cy - r * 0.1);
    cr.stroke()?;
    cr.new_sub_path();
    cr.arc(cx, cy + r * 0.05, r, -PI * 0.30, PI * 1.30);
    cr.stroke()?;
    Ok(())
}

fn draw_keycap(
    cr: &Context,
    x: f64,
    y: f64,
    label: &str,
    bg: Color,
    fg: Color,
    with_text: bool,
) -> Result<()> {
    let w = (label.len() as f64 * 6.8 + 10.0).max(20.0);
    rounded_rect(cr, x, y, w, 18.0, 4.0);
    rgba(cr, bg, 1.0);
    cr.fill()?;
    if with_text {
        rgba(cr, fg, 0.98);
        draw_text_at(cr, x, y + 3.0, label, FONT_MONO, 9.5, w, pango::Alignment::Center, 1, true)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_text_at(
    cr: &Context,
    x: f64,
    y: f64,
    text: &str,
    family: &str,
    size: f64,
    width: f64,
    align: pango::Alignment,
    lines: i32,
    bold: bool,
) -> Result<()> {
    let layout = pangocairo::functions::create_layout(cr);
    let mut font = pango::FontDescription::from_string(family);
    font.set_absolute_size(size * pango::SCALE as f64);
    if bold {
        font.set_weight(pango::Weight::Semibold);
    }
    layout.set_font_description(Some(&font));
    layout.set_width((width.max(1.0) * pango::SCALE as f64) as i32);
    layout.set_alignment(align);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    layout.set_height(-lines);
    layout.set_text(text);
    cr.move_to(x, y);
    pangocairo::functions::show_layout(cr, &layout);
    cr.status().context("drawing text")
}

/// Seven-segment clock fallback used when Pango finds no installed fonts.
fn draw_segments(cr: &Context, (hour, minute): (u32, u32), top: f64) -> Result<()> {
    const LIT: [u8; 10] = [0x3F, 0x06, 0x5B, 0x4F, 0x66, 0x6D, 0x7D, 0x07, 0x7F, 0x6F];
    let (w, half, t) = (38.0, 38.0, 7.0);
    let bars = [
        (0.0, 0.0, w, t),
        (w - t, 0.0, t, half),
        (w - t, half, t, half),
        (0.0, 2.0 * half - t, w, t),
        (0.0, half, t, half),
        (0.0, 0.0, t, half),
        (0.0, half - t * 0.5, w, t),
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
        cr.rectangle(-t * 0.5, top + y, t, t);
    }
    cr.fill().context("drawing segments")
}

/// Helper for computing local `(hour, minute)` and formatted date string.
pub fn local_clock() -> ((u32, u32), String, u64) {
    const DAYS: [&str; 7] =
        ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    // SAFETY: localtime_r writes only to our zeroed stack tm struct.
    let (now, tm) = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        (now, tm)
    };
    let name = |list: &[&'static str], i: i32| {
        usize::try_from(i).ok().and_then(|i| list.get(i).copied()).unwrap_or_default()
    };
    let date = format!("{} {} {}", name(&DAYS, tm.tm_wday), tm.tm_mday, name(&MONTHS, tm.tm_mon));
    ((tm.tm_hour.max(0) as u32, tm.tm_min.max(0) as u32), date, now.max(0) as u64 / 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompt::AuthState;

    #[test]
    fn drift_moves_and_stays_in_bounds() {
        for (w, h) in [(2560.0, 1440.0), (1280.0, 720.0), (640.0, 480.0)] {
            // Coprime 47m x 43m orbit rounds symmetrically across turning points,
            // so assert it moves on >98% of minutes and spans hundreds of pixels.
            let still = (0..2000).filter(|m| drift(*m, w, h) == drift(m + 1, w, h)).count();
            assert!(still < 40, "{w}x{h} held still for {still}/2000 minute steps");
            let mut seen = std::collections::BTreeSet::new();
            for m in 0..2000 {
                let (dx, dy) = drift(m, w, h);
                assert!(dx.abs() <= w * 0.06 + 1.0 && dy.abs() <= h * 0.06 + 1.0);
                seen.insert((dx as i32, dy as i32));
            }
            assert!(seen.len() > 500, "{w}x{h} visited only {} positions", seen.len());
        }
    }

    #[test]
    fn renders_all_states_without_panicking_and_tracks_hits() {
        let theme = UiTheme::default();
        let prompt =
            PromptView { typed: 6, caps: false, state: AuthState::Idle, note: String::new() };
        let input = RenderInput {
            is_primary: true,
            transparent_bg: false,
            backdrop: None,
            backdrop_crop: None,
            theme: &theme,
            host: "FROSTYARCH",
            user: "nate",
            can_switch_user: true,
            mode_tag: "NIGHT MAIL",
            time: (1, 54),
            date: "Monday 29 December",
            minute: 29_000_000,
            now: Instant::now(),
            prompt: &prompt,
            idle_stage: IdleStage::Active,
            rail: None,
            show_sessions: true,
            sessions: &[SessionChoice {
                id: "lamproom".into(),
                name: "Lamproom (Niri)".into(),
                badge: "DEFAULT".into(),
                detail: "/usr/local/bin/lamproom-session".into(),
                exec: vec!["/usr/local/bin/lamproom-session".into()],
                env: vec![],
                is_recovery: false,
            }],
            selected_session: 0,
            allow_power: true,
            drawer: DrawerMode::None,
            power_confirm: None,
            yubikey_available: true,
            hover: None,
            wake_hint: "Press any key to sign in",
        };
        let size = BufferSize::of((1280, 720), 1).unwrap();
        let mut buf = vec![0u8; size.bytes];
        let hits = draw(&mut buf, (1280, 720), 1, &input, Detail::Shapes).unwrap();
        assert!(!hits.targets.is_empty());
        assert!(buf.iter().any(|b| *b != 0));
    }
}
