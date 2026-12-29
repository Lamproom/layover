//! Suite theme loader backed by `bar_anchor::palette::Palette` and
//! `layover_core::greeter::read_text_bounded` (symlink-safe, size-capped).

use bar_anchor::palette::{Palette, Rgb, ThemeId};
use layover_core::greeter::read_text_bounded;
use serde::Deserialize;
use std::path::Path;

pub type Color = (f64, f64, f64);

pub fn to_color(c: Rgb) -> Color {
    (c.0 as f64 / 255.0, c.1 as f64 / 255.0, c.2 as f64 / 255.0)
}

#[derive(Clone, Debug)]
pub struct UiTheme {
    pub id: ThemeId,
    pub palette: Palette,
    pub scale_factor: f64,
}

impl Default for UiTheme {
    fn default() -> Self {
        Self { id: ThemeId::Nord, palette: Palette::for_theme(ThemeId::Nord), scale_factor: 1.0 }
    }
}

#[derive(Deserialize)]
struct RawTheme {
    theme: Option<String>,
    drawer: Option<RawDrawer>,
}

#[derive(Deserialize)]
struct RawDrawer {
    scale_factor: Option<f64>,
}

impl UiTheme {
    /// Load active suite theme from `theme.json`, falling back cleanly to Nord.
    pub fn load(path: Option<&Path>) -> Self {
        let Some(path) = path else { return Self::default() };
        let Ok(raw) = read_text_bounded(path) else { return Self::default() };
        Self::parse(&raw)
    }

    pub fn parse(raw: &str) -> Self {
        let Ok(doc) = serde_json::from_str::<RawTheme>(raw) else { return Self::default() };
        let id = doc.theme.as_deref().and_then(ThemeId::parse).unwrap_or(ThemeId::Nord);
        let scale_factor = doc
            .drawer
            .and_then(|d| d.scale_factor)
            .filter(|f| f.is_finite())
            .map(|f| f.clamp(0.8, 1.6))
            .unwrap_or(1.0);
        Self { id, palette: Palette::for_theme(id), scale_factor }
    }

    /// Always dark-ground friendly for OLED lock/greeter surfaces: when the
    /// user picks a light desktop theme (`Paper` / `Latte`), keep its accent
    /// hues over a dark Nord well so an OLED panel never lights up at login.
    pub fn surface_palette(&self) -> Palette {
        if !self.id.is_light() {
            return self.palette;
        }
        let mut base = Palette::for_theme(ThemeId::Nord);
        base.accent = self.palette.accent;
        base.frost = self.palette.accent;
        base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_theme_and_clamps_scale_or_falls_back_to_nord() {
        let t = UiTheme::parse(r#"{"theme":"gruvbox","drawer":{"scale_factor":1.25}}"#);
        assert_eq!(t.id, ThemeId::Gruvbox);
        assert_eq!(t.scale_factor, 1.25);

        let hi = UiTheme::parse(r#"{"theme":"tokyo-night","drawer":{"scale_factor":9.0}}"#);
        assert_eq!(hi.scale_factor, 1.6);

        let bad = UiTheme::parse("{not json");
        assert_eq!(bad.id, ThemeId::Nord);
        assert_eq!(bad.scale_factor, 1.0);

        let paper = UiTheme::parse(r#"{"theme":"paper"}"#);
        assert_eq!(paper.surface_palette().well, Palette::for_theme(ThemeId::Nord).well);
    }
}
