//! Zeroizing password buffer, key mapping, auth state machine, YubiKey touch
//! cue detection, wrong-password shake timing, and `pam_faillock` countdown
//! parsing shared by `layover-lock` and `layover-greeter`.

use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

/// PAM accepts up to 512 bytes including the closing NUL (`PAM_MAX_RESP_SIZE`).
pub const MAX_PASSWORD_BYTES: usize = 511;

/// Duration of the horizontal shake feedback after a failed auth attempt.
pub const SHAKE_DURATION: Duration = Duration::from_millis(380);

/// Maximum lines retained in the PAM status note.
const NOTE_LINES: usize = 4;

/// Typed password stored in a fixed-capacity UTF-8 buffer that never reallocates
/// and zeroes every byte on delete, clear, or drop.
pub struct Password(Zeroizing<Vec<u8>>);

impl Default for Password {
    fn default() -> Self {
        Self::new()
    }
}

impl Password {
    pub fn new() -> Password {
        Password(Zeroizing::new(Vec::with_capacity(MAX_PASSWORD_BYTES)))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Character count for drawing masked dots.
    pub fn chars(&self) -> usize {
        self.0.iter().filter(|b| !continues(**b)).count()
    }

    /// Append typed text, skipping control characters and capping at
    /// [`MAX_PASSWORD_BYTES`].
    pub fn insert(&mut self, text: &str) {
        for c in text.chars().filter(|c| !c.is_control()) {
            let mut buf = [0u8; 4];
            let bytes = c.encode_utf8(&mut buf).as_bytes();
            if self.0.len() + bytes.len() <= MAX_PASSWORD_BYTES {
                self.0.extend_from_slice(bytes);
            }
            buf.zeroize();
        }
    }

    pub fn backspace(&mut self) {
        while let Some(last) = self.0.last_mut() {
            let more = continues(*last);
            last.zeroize();
            self.0.pop();
            if !more {
                break;
            }
        }
    }

    pub fn delete_word(&mut self) {
        while self.0.last() == Some(&b' ') {
            self.backspace();
        }
        while self.0.last().is_some_and(|b| *b != b' ') {
            self.backspace();
        }
    }

    pub fn clear(&mut self) {
        self.0.zeroize();
    }

    /// Move the password out and leave a fresh empty zeroized buffer behind.
    pub fn take(&mut self) -> Zeroizing<Vec<u8>> {
        std::mem::take(self).0
    }
}

fn continues(b: u8) -> bool {
    b & 0xC0 == 0x80
}

/// Abstract key action used by both `layover-lock` and `layover-greeter`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Text,
    Backspace,
    DeleteWord,
    Clear,
    Submit,
    TouchKey,
    ToggleSessions,
    TogglePower,
    PickIndex(usize),
    NavUp,
    NavDown,
    Nothing,
}

#[cfg(target_os = "linux")]
pub fn map_keysym(
    sym: smithay_client_toolkit::seat::keyboard::Keysym,
    ctrl: bool,
    command: bool,
    drawer_open: bool,
) -> Key {
    use smithay_client_toolkit::seat::keyboard::Keysym;
    if drawer_open {
        return match sym {
            Keysym::Escape => Key::Clear,
            Keysym::Up | Keysym::Left | Keysym::k | Keysym::K | Keysym::h | Keysym::H => Key::NavUp,
            Keysym::Down | Keysym::Right | Keysym::j | Keysym::J | Keysym::l | Keysym::L => {
                Key::NavDown
            }
            Keysym::Return | Keysym::KP_Enter | Keysym::ISO_Enter => Key::Submit,
            Keysym::_1 => Key::PickIndex(0),
            Keysym::_2 => Key::PickIndex(1),
            Keysym::_3 => Key::PickIndex(2),
            Keysym::_4 => Key::PickIndex(3),
            Keysym::_5 => Key::PickIndex(4),
            Keysym::_6 => Key::PickIndex(5),
            Keysym::F3 => Key::ToggleSessions,
            Keysym::F4 => Key::TogglePower,
            _ => Key::Nothing,
        };
    }
    match sym {
        Keysym::Return | Keysym::KP_Enter | Keysym::ISO_Enter => Key::Submit,
        Keysym::Escape => Key::Clear,
        Keysym::F2 => Key::TouchKey,
        Keysym::F3 => Key::ToggleSessions,
        Keysym::F4 => Key::TogglePower,
        Keysym::BackSpace if ctrl => Key::DeleteWord,
        Keysym::BackSpace => Key::Backspace,
        Keysym::u | Keysym::U if ctrl => Key::Clear,
        Keysym::w | Keysym::W if ctrl => Key::DeleteWord,
        _ if ctrl || command => Key::Nothing,
        _ => Key::Text,
    }
}

/// Visual authentication state rendered by the Signal-Box card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthState {
    Idle,
    TouchKey { message: String },
    Checking { step: String },
    Failed { message: String, shake_until: Instant },
    LockedOut { message: String, remaining_secs: Option<u64>, at: Instant },
}

impl AuthState {
    pub fn is_busy(&self) -> bool {
        matches!(self, Self::TouchKey { .. } | Self::Checking { .. })
    }

    pub fn is_locked_out(&self, now: Instant) -> bool {
        match self {
            Self::LockedOut { remaining_secs: Some(secs), at, .. } => {
                now.saturating_duration_since(*at) < Duration::from_secs(*secs)
            }
            // Without a parsed duration, keep the banner visible but let PAM
            // remain authoritative (e.g. after `faillock --reset`).
            Self::LockedOut { remaining_secs: None, .. } => false,
            _ => false,
        }
    }

    pub fn lockout_remaining(&self, now: Instant) -> Option<u64> {
        match self {
            Self::LockedOut { remaining_secs: Some(secs), at, .. } => {
                let elapsed = now.saturating_duration_since(*at).as_secs();
                Some(secs.saturating_sub(elapsed))
            }
            _ => None,
        }
    }

    /// Horizontal damped shake offset in logical pixels while a failure is fresh.
    pub fn shake_offset(&self, now: Instant) -> f64 {
        let Self::Failed { shake_until, .. } = self else { return 0.0 };
        if now >= *shake_until {
            return 0.0;
        }
        let left = shake_until.saturating_duration_since(now).as_secs_f64();
        let total = SHAKE_DURATION.as_secs_f64();
        let p = (1.0 - left / total).clamp(0.0, 1.0);
        (p * 5.0 * std::f64::consts::PI).sin() * (1.0 - p) * 14.0
    }

    pub fn is_shaking(&self, now: Instant) -> bool {
        matches!(self, Self::Failed { shake_until, .. } if now < *shake_until)
    }
}

/// Snapshot of prompt state for rendering (never contains the password bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptView {
    pub typed: usize,
    pub caps: bool,
    pub state: AuthState,
    pub note: String,
}

/// Prompt state machine shared by `layover-lock` and `layover-greeter`.
pub struct Prompt {
    pub password: Password,
    pub state: AuthState,
    pub caps: bool,
    pub note: String,
}

impl Default for Prompt {
    fn default() -> Self {
        Self::new()
    }
}

impl Prompt {
    pub fn new() -> Self {
        Self { password: Password::new(), state: AuthState::Idle, caps: false, note: String::new() }
    }

    pub fn view(&self) -> PromptView {
        PromptView {
            typed: self.password.chars(),
            caps: self.caps,
            state: self.state.clone(),
            note: self.note.clone(),
        }
    }

    /// Handle an editing or submit key. Returns `Some(password)` only when a
    /// non-empty password should be sent to PAM / `greetd`.
    pub fn press(&mut self, key: Key, text: &str, now: Instant) -> Option<Zeroizing<Vec<u8>>> {
        if let AuthState::LockedOut { remaining_secs: Some(_), .. } = self.state
            && !self.state.is_locked_out(now)
        {
            self.state = AuthState::Idle;
            self.note.clear();
        }
        match key {
            Key::Submit => {
                // A lockout only counts down: PAM decides, and it may have let
                // go sooner than the minutes it said.
                if self.password.is_empty() || self.state.is_busy() {
                    return None;
                }
                self.state = AuthState::Checking { step: "Checking...".into() };
                self.note.clear();
                return Some(self.password.take());
            }
            Key::Text => self.password.insert(text),
            Key::Backspace => self.password.backspace(),
            Key::DeleteWord => self.password.delete_word(),
            Key::Clear => {
                // Keep in-flight TouchKey/Checking busy until the worker returns
                // so a second auth attempt cannot race the open PAM transaction.
                self.password.clear();
            }
            _ => return None,
        }
        if matches!(self.state, AuthState::Failed { .. }) && !self.password.is_empty() {
            self.state = AuthState::Idle;
        }
        None
    }

    /// Enter waiting-for-security-key state (triggered by `[F2]` or PAM cue).
    pub fn begin_touch_key(&mut self, message: impl Into<String>) {
        let msg = sanitize_line(&message.into(), 120);
        self.note = msg.clone();
        self.state = AuthState::TouchKey { message: msg };
    }

    /// Move to the checking progress indicator with a short step label.
    pub fn set_checking(&mut self, step: impl Into<String>) {
        self.state = AuthState::Checking { step: sanitize_line(&step.into(), 48) };
    }

    /// Append a sanitized PAM info line; automatically transitions to
    /// [`AuthState::TouchKey`] if the line looks like a security-key touch prompt.
    pub fn heard_info(&mut self, raw: &str) {
        let text = sanitize_multiline(raw, 240);
        if text.is_empty() {
            return;
        }
        if let Some(secs) = parse_lockout(&text) {
            self.state = AuthState::LockedOut {
                message: text.clone(),
                remaining_secs: secs,
                at: Instant::now(),
            };
            self.note = text;
            return;
        }
        if !self.state.is_busy() {
            return;
        }
        if is_touch_cue(&text) {
            self.state = AuthState::TouchKey { message: text.clone() };
        }
        self.push_note(&text);
    }

    /// Record a failed attempt, detecting `pam_faillock` lockouts and setting
    /// the damped shake window for normal errors.
    pub fn failed(&mut self, raw: &str, now: Instant) {
        let text = sanitize_multiline(raw, 240);
        let msg = if text.is_empty() { "Wrong password".into() } else { text };
        if let Some(rem) = parse_lockout(&msg) {
            self.state =
                AuthState::LockedOut { message: msg.clone(), remaining_secs: rem, at: now };
            self.note = msg;
            return;
        }
        self.note = msg.clone();
        self.state = AuthState::Failed { message: msg, shake_until: now + SHAKE_DURATION };
    }

    /// Move to password entry while keeping the underlying PAM/`greetd`
    /// transaction open after a touch-only request reached a password prompt.
    pub fn need_password(&mut self, msg: impl Into<String>) {
        self.state = AuthState::Idle;
        self.note = sanitize_line(&msg.into(), 120);
    }

    /// Reset to idle after canceling a session or returning from an error.
    pub fn reset_idle(&mut self) {
        self.state = AuthState::Idle;
        self.note.clear();
    }

    fn push_note(&mut self, text: &str) {
        let old = self.note.lines().filter(|l| !text.lines().any(|t| t == *l));
        let lines: Vec<&str> = old.chain(text.lines()).collect();
        let start = lines.len().saturating_sub(NOTE_LINES);
        self.note = lines[start..].join("\n");
    }
}

/// Remove control and bidi override characters so untrusted PAM messages cannot
/// spoof the prompt UI.
pub fn sanitize_line(text: &str, max_chars: usize) -> String {
    let hidden = |c: char| {
        matches!(
            c,
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'
        )
    };
    let clean: String = text
        .chars()
        .filter(|c| !hidden(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    match collapsed.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}...", &collapsed[..end]),
        None => collapsed,
    }
}

fn sanitize_multiline(text: &str, max_chars: usize) -> String {
    let lines: Vec<String> =
        text.lines().map(|l| sanitize_line(l, max_chars)).filter(|l| !l.is_empty()).collect();
    lines.join("\n")
}

/// True when a PAM informational message asks the user to touch a hardware key.
pub fn is_touch_cue(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["touch", "fido", "yubikey", "security key", "presence", "tap the device", "touch the device"]
        .iter()
        .any(|needle| lower.contains(needle))
}

/// Detect a `pam_faillock` account lockout message. Returns `Some(Some(secs))`
/// when a remaining duration can be parsed, `Some(None)` when locked without a
/// parsed duration, and `None` otherwise.
pub fn parse_lockout(text: &str) -> Option<Option<u64>> {
    let lower = text.to_ascii_lowercase();
    if !(lower.contains("account is locked")
        || lower.contains("account locked")
        || lower.contains("locked due to"))
    {
        return None;
    }
    let words: Vec<&str> =
        lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let mut mins: Option<u64> = None;
    let mut secs: Option<u64> = None;
    for pair in words.windows(2) {
        let Ok(n) = pair[0].parse::<u64>() else { continue };
        match pair[1] {
            "minute" | "minutes" | "min" | "mins" => mins = Some(n),
            "second" | "seconds" | "sec" | "secs" => secs = Some(n),
            _ => {}
        }
    }
    let total = mins.map(|m| m.saturating_mul(60)).unwrap_or(0) + secs.unwrap_or(0);
    if total > 0 { Some(Some(total)) } else { Some(None) }
}

/// Format seconds as `MM:SS` for lockout countdown display.
pub fn format_mm_ss(secs: u64) -> String {
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_edits_utf8_caps_and_zeroizes() {
        let mut p = Password::new();
        p.insert("a\r\n\0b");
        assert_eq!(&p.0[..], b"ab");
        p.clear();
        p.insert("häst ключ");
        assert_eq!(p.chars(), 9);
        p.backspace();
        assert_eq!(&p.0[..], "häst клю".as_bytes());
        p.insert("  ");
        p.delete_word();
        assert_eq!(&p.0[..], "häst ".as_bytes());
        p.delete_word();
        assert!(p.is_empty());

        let ptr = p.0.as_ptr();
        for _ in 0..700 {
            p.insert("x");
        }
        assert_eq!((p.0.len(), p.0.as_ptr()), (MAX_PASSWORD_BYTES, ptr));
        p.clear();
        // SAFETY: fixed-capacity allocation holds MAX_PASSWORD_BYTES bytes.
        let raw = unsafe { std::slice::from_raw_parts(ptr, 8) };
        assert_eq!(raw, [0; 8]);
    }

    #[test]
    fn touch_cue_and_lockout_parsers_handle_real_pam_messages() {
        assert!(is_touch_cue("Please touch the device."));
        assert!(is_touch_cue("Insert your FIDO2 security key"));
        assert!(!is_touch_cue("Wrong password"));

        assert_eq!(
            parse_lockout(
                "The account is locked due to 3 failed logins. (10 minutes left to unlock)"
            ),
            Some(Some(600))
        );
        assert_eq!(parse_lockout("Account locked for 45 seconds"), Some(Some(45)));
        assert_eq!(parse_lockout("Account locked"), Some(None));
        assert_eq!(parse_lockout("Wrong password"), None);
        assert_eq!(format_mm_ss(582), "09:42");
    }

    #[test]
    fn failed_sets_shake_then_decays_and_a_lockout_counts_down() {
        let now = Instant::now();
        let mut p = Prompt::new();
        p.press(Key::Text, "secret", now);
        assert!(p.press(Key::Submit, "", now).is_some());
        p.heard_info("Please touch the device.");
        assert!(matches!(p.state, AuthState::TouchKey { .. }));

        p.failed("Wrong password", now);
        assert!(p.state.is_shaking(now + Duration::from_millis(50)));
        assert!(p.state.shake_offset(now + Duration::from_millis(40)).abs() > 0.0);
        assert_eq!(p.state.shake_offset(now + SHAKE_DURATION), 0.0);

        p.failed("The account is locked due to 3 failed logins. (10 minutes left)", now);
        assert!(p.state.is_locked_out(now));
        // The countdown is only what PAM said: the lockout may be over.
        p.press(Key::Text, "retry", now);
        assert!(p.state.is_locked_out(now), "typing leaves the countdown");
        assert!(p.press(Key::Submit, "", now).is_some());
        p.failed("The account is locked due to 3 failed logins. (10 minutes left)", now);
        assert!(!p.state.is_locked_out(now + Duration::from_secs(601)));
    }
}
