//! Session discovery for `layover-greeter`.
//! Always exposes the curated Lamproom sessions (`Lamproom (Default)`,
//! `Lamproom (Minimal)`, and `Safe Shell (TTY)`), followed by any non-hidden
//! `/usr/share/wayland-sessions/*.desktop` entries.

use layover_ui::render::SessionChoice;
use std::path::Path;

const STATE_FILE: &str = "/var/lib/greetd/last-session";

pub fn discover(default_label: &str) -> (Vec<SessionChoice>, usize) {
    discover_with(
        default_label,
        Path::new("/usr/share/wayland-sessions"),
        Path::new(STATE_FILE),
        |p| Path::new(p).is_file(),
    )
}

fn is_hidden_desktop_entry(entry: &SessionChoice, primary_exec: &[String]) -> bool {
    matches!(entry.id.as_str(), "lamproom" | "lamproom-niri" | "lamproom-game" | "niri" | "roadbed")
        || entry.exec == primary_exec
}

fn discover_with(
    default_label: &str,
    desktop_dir: &Path,
    state_file: &Path,
    exists: impl Fn(&str) -> bool,
) -> (Vec<SessionChoice>, usize) {
    let mut list = Vec::new();
    let has_roadbed = exists("/usr/bin/roadbed");

    // 1. Primary Lamproom session.
    let primary_exec = if exists("/usr/bin/lamproom-session") {
        vec!["/usr/bin/lamproom-session".into(), "start".into()]
    } else if exists("/usr/bin/roadbed-session") {
        vec!["/usr/bin/roadbed-session".into()]
    } else {
        vec!["/usr/bin/niri-session".into()]
    };
    list.push(SessionChoice {
        id: "lamproom".into(),
        name: "Lamproom (Default)".into(),
        badge: "DEFAULT".into(),
        detail: format!("{} · Wayland desktop", primary_exec.join(" ")),
        exec: primary_exec.clone(),
        env: vec![("LAMPROOM_SESSION".into(), "1".into())],
        is_recovery: false,
    });

    // 2. Minimal Lamproom session (bare compositor + kitty, skips autostart apps).
    let minimal_exec = if exists("/usr/local/bin/lamproom-minimal-session") {
        vec!["/usr/local/bin/lamproom-minimal-session".into()]
    } else if exists("/usr/bin/lamproom-minimal-session") {
        vec!["/usr/bin/lamproom-minimal-session".into()]
    } else if has_roadbed {
        vec!["/usr/bin/roadbed".into(), "--session".into()]
    } else {
        vec!["/usr/bin/niri".into(), "--session".into()]
    };
    let minimal_detail = if has_roadbed {
        "Bare Roadbed + kitty only · skips autostart apps"
    } else {
        "Bare Niri + kitty only · skips autostart apps"
    };
    list.push(SessionChoice {
        id: "lamproom-minimal".into(),
        name: "Lamproom (Minimal)".into(),
        badge: "MINIMAL".into(),
        detail: minimal_detail.into(),
        exec: minimal_exec,
        env: vec![("LAMPROOM_SESSION".into(), "1".into())],
        is_recovery: true,
    });

    // 3. Zero-GPU Arch rescue TTY shell (fixes broken NVIDIA / compositor updates).
    list.push(SessionChoice {
        id: "safe-tty".into(),
        name: "Safe Shell (TTY)".into(),
        badge: "ARCH RESCUE".into(),
        detail: "/bin/bash on VT1 · zero GPU / zero compositor".into(),
        exec: vec!["/bin/bash".into(), "-l".into()],
        env: vec![("LAMPROOM_SAFE_SHELL".into(), "1".into())],
        is_recovery: true,
    });

    // 4. Other installed third-party Wayland sessions.
    for entry in scan_desktop_dir(desktop_dir) {
        if is_hidden_desktop_entry(&entry, &primary_exec) {
            continue;
        }
        if !list.iter().any(|s| s.name == entry.name) {
            list.push(entry);
        }
    }

    let preferred = std::fs::read_to_string(state_file)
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
    fn curated_sessions_and_hidden_desktop_entries() {
        let dir = std::env::temp_dir().join(format!("layover-sessions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, body: &str| {
            std::fs::write(dir.join(name), body).unwrap();
        };
        write(
            "lamproom.desktop",
            "[Desktop Entry]\nName=Lamproom\nExec=/usr/bin/lamproom-session start\n",
        );
        write(
            "lamproom-game.desktop",
            "[Desktop Entry]\nName=Lamproom (Game Mode)\nExec=/usr/bin/lamproom-session start --profile game\n",
        );
        write("niri.desktop", "[Desktop Entry]\nName=Niri\nExec=niri-session\n");
        write("roadbed.desktop", "[Desktop Entry]\nName=Roadbed\nExec=roadbed-session\n");
        write("custom.desktop", "[Desktop Entry]\nName=Custom\nExec=/usr/bin/custom-wm\n");

        let state = dir.join("last-session");
        let (list, selected) = discover_with("", &dir, &state, |p| {
            matches!(
                p,
                "/usr/bin/lamproom-session"
                    | "/usr/bin/lamproom-minimal-session"
                    | "/usr/bin/roadbed"
            )
        });
        let names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["Lamproom (Default)", "Lamproom (Minimal)", "Safe Shell (TTY)", "Custom",]
        );
        assert_eq!(selected, 0);
        assert_eq!(list[0].badge, "DEFAULT");
        assert_eq!(list[1].badge, "MINIMAL");
        assert!(list[1].detail.contains("Roadbed"));
        assert_eq!(list[2].badge, "ARCH RESCUE");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
