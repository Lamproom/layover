//! Session discovery for `layover-greeter`.
//! Always exposes the curated Lamproom desktop plus Arch rescue sessions
//! (`Safe Shell (TTY)` and `Minimal Recovery`), followed by any installed
//! `/usr/share/wayland-sessions/*.desktop` entries.

use layover_ui::render::SessionChoice;
use std::path::Path;

const STATE_FILE: &str = "/var/lib/greetd/last-session";

pub fn discover(default_label: &str) -> (Vec<SessionChoice>, usize) {
    let mut list = Vec::new();

    // 1. Primary Lamproom (Niri) session.
    let primary_exec = if Path::new("/usr/local/bin/lamproom-session").is_file() {
        vec!["/usr/local/bin/lamproom-session".into()]
    } else if Path::new("/usr/bin/lamproom-session").is_file() {
        vec!["/usr/bin/lamproom-session".into()]
    } else {
        vec!["/usr/bin/niri-session".into()]
    };
    list.push(SessionChoice {
        id: "lamproom-niri".into(),
        name: "Lamproom (Niri)".into(),
        badge: "DEFAULT".into(),
        detail: format!("{} · Wayland desktop", primary_exec[0]),
        exec: primary_exec,
        env: vec![("LAMPROOM_SESSION".into(), "1".into())],
        is_recovery: false,
    });

    // 2. Zero-GPU Arch rescue TTY shell (fixes broken NVIDIA / compositor updates).
    list.push(SessionChoice {
        id: "safe-tty".into(),
        name: "Safe Shell (TTY)".into(),
        badge: "ARCH RESCUE".into(),
        detail: "/bin/bash on VT1 · zero GPU / zero compositor".into(),
        exec: vec!["/bin/bash".into(), "-l".into()],
        env: vec![("LAMPROOM_SAFE_SHELL".into(), "1".into())],
        is_recovery: true,
    });

    // 3. Minimal Recovery (bare Niri + kitty, skips autostart apps).
    let minimal_exec = if Path::new("/usr/local/bin/lamproom-minimal-session").is_file() {
        vec!["/usr/local/bin/lamproom-minimal-session".into()]
    } else if Path::new("/usr/bin/lamproom-minimal-session").is_file() {
        vec!["/usr/bin/lamproom-minimal-session".into()]
    } else {
        vec!["/usr/bin/niri".into(), "--session".into()]
    };
    list.push(SessionChoice {
        id: "minimal-recovery".into(),
        name: "Minimal Recovery".into(),
        badge: "FALLBACK".into(),
        detail: "Bare Niri + kitty only · skips autostart apps".into(),
        exec: minimal_exec,
        env: vec![("LAMPROOM_SESSION".into(), "1".into())],
        is_recovery: true,
    });

    // 4. Other installed Wayland sessions (e.g., future custom Lamproom compositor).
    for entry in scan_desktop_dir(Path::new("/usr/share/wayland-sessions")) {
        if entry.id == "lamproom-niri" || entry.id == "niri" {
            continue;
        }
        if !list.iter().any(|s| s.name == entry.name) {
            list.push(entry);
        }
    }

    let preferred = std::fs::read_to_string(STATE_FILE)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let selected = (!default_label.is_empty())
        .then(|| list.iter().position(|s| s.name == default_label || s.id == default_label))
        .flatten()
        .or_else(|| preferred.as_deref().and_then(|id| list.iter().position(|s| s.id == id)))
        .unwrap_or(0);
    (list, selected)
}

pub fn save_last(session: &SessionChoice) {
    if session.is_recovery {
        return;
    }
    let _ = layover_core::greeter::write_atomic_mode(
        Path::new(STATE_FILE),
        session.id.as_bytes(),
        0o640,
    );
}

fn scan_desktop_dir(dir: &Path) -> Vec<SessionChoice> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
            continue;
        }
        let Ok(text) = layover_core::greeter::read_text_bounded(&path) else { continue };
        let Some(parsed) = parse_desktop(&path, &text) else { continue };
        out.push(parsed);
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn parse_desktop(path: &Path, text: &str) -> Option<SessionChoice> {
    let mut in_entry = false;
    let mut name = None;
    let mut exec = None;
    let mut comment = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        if let Some(v) = line.strip_prefix("Name=") {
            name = Some(v.trim().to_string());
        } else if let Some(v) = line.strip_prefix("Exec=") {
            exec = Some(v.trim().to_string());
        } else if let Some(v) = line.strip_prefix("Comment=") {
            comment = Some(v.trim().to_string());
        }
    }
    let name = name.filter(|s| !s.is_empty())?;
    let exec_line = exec.filter(|s| !s.is_empty())?;
    let parts = split_exec(&exec_line);
    if parts.is_empty() {
        return None;
    }
    let id = path.file_stem()?.to_string_lossy().into_owned();
    Some(SessionChoice {
        id,
        name,
        badge: "SESSION".into(),
        detail: comment.unwrap_or_else(|| exec_line.clone()),
        exec: parts,
        env: vec![],
        is_recovery: false,
    })
}

fn split_exec(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut esc = false;
    for ch in line.chars() {
        if esc {
            cur.push(ch);
            esc = false;
            continue;
        }
        match ch {
            '\\' if quote != Some('\'') => esc = true,
            '"' | '\'' if quote.is_none() => quote = Some(ch),
            c if Some(c) == quote => quote = None,
            c if c.is_whitespace() && quote.is_none() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_desktop_entries_and_quoted_exec() {
        let txt = "[Desktop Entry]\nName=Custom Compositor\nExec=/usr/bin/custom-comp --flag \"a b\"\nComment=Test session\n";
        let s =
            parse_desktop(Path::new("/usr/share/wayland-sessions/custom.desktop"), txt).unwrap();
        assert_eq!(s.id, "custom");
        assert_eq!(s.name, "Custom Compositor");
        assert_eq!(s.exec, vec!["/usr/bin/custom-comp", "--flag", "a b"]);
    }

    #[test]
    fn keeps_future_lamproom_compositor_entry() {
        let txt = "[Desktop Entry]\nName=Lamproom\nExec=/usr/bin/lamproom-compositor\n";
        let s =
            parse_desktop(Path::new("/usr/share/wayland-sessions/lamproom.desktop"), txt).unwrap();
        assert_ne!(s.id, "lamproom-niri");
        assert_ne!(s.id, "niri");
        assert_eq!(s.name, "Lamproom");
    }
}
