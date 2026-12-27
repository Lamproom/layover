//! What is typed and what became of it: the password buffer, the keys that
//! edit it, and the state every output shows. No I/O.

use smithay_client_toolkit::seat::keyboard::Keysym;
use zeroize::{Zeroize, Zeroizing};

/// PAM takes 512 bytes with the closing NUL (`PAM_MAX_RESP_SIZE`).
const MAX: usize = 511;

/// The most lines the note keeps of a check that goes on.
const NOTE_LINES: usize = 4;

/// The typed password as UTF-8. It never grows past its first allocation,
/// so no copy is left behind, and every byte is zeroed as it goes.
pub struct Password(Zeroizing<Vec<u8>>);

impl Password {
    pub fn new() -> Password {
        Password(Zeroizing::new(Vec::with_capacity(MAX)))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How many characters it has, for the dots.
    pub fn chars(&self) -> usize {
        self.0.iter().filter(|b| !continues(**b)).count()
    }

    /// Add typed text. Control characters (Enter's, a NUL) are not text, and
    /// what no longer fits is left out.
    pub fn insert(&mut self, text: &str) {
        for c in text.chars().filter(|c| !c.is_control()) {
            let mut buf = [0; 4];
            let bytes = c.encode_utf8(&mut buf).as_bytes();
            if self.0.len() + bytes.len() <= MAX {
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

    /// Delete the last word and the spaces after it.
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

    /// The password, leaving an empty one.
    fn take(&mut self) -> Zeroizing<Vec<u8>> {
        std::mem::replace(self, Password::new()).0
    }
}

/// Whether a UTF-8 byte continues a character.
fn continues(b: u8) -> bool {
    b & 0xC0 == 0x80
}

/// What a key does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Text,
    Backspace,
    DeleteWord,
    Clear,
    Submit,
    Nothing,
}

/// Reads a key press. `command` is Alt or the logo key, whose keys belong to
/// shortcuts and not to a password.
pub fn key(sym: Keysym, ctrl: bool, command: bool) -> Key {
    match sym {
        Keysym::Return | Keysym::KP_Enter | Keysym::ISO_Enter => Key::Submit,
        Keysym::Escape => Key::Clear,
        Keysym::BackSpace if ctrl => Key::DeleteWord,
        Keysym::BackSpace => Key::Backspace,
        Keysym::u | Keysym::U if ctrl => Key::Clear,
        Keysym::w | Keysym::W if ctrl => Key::DeleteWord,
        _ if ctrl || command => Key::Nothing,
        _ => Key::Text,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Idle,
    /// PAM has a password and has not said yet.
    Checking,
    Failed,
}

pub struct Prompt {
    pub password: Password,
    pub status: Status,
    pub caps: bool,
    /// What PAM says about the try it is checking (to touch a key), then
    /// what it said about the last one: a lockout and how long it lasts.
    pub note: String,
}

impl Prompt {
    pub fn new() -> Prompt {
        Prompt { password: Password::new(), status: Status::Idle, caps: false, note: String::new() }
    }

    /// Apply a key. Returns the password to check when it asks for that:
    /// never an empty one, which would count as a failed login, and never
    /// while another is being checked.
    pub fn press(&mut self, key: Key, text: &str) -> Option<Zeroizing<Vec<u8>>> {
        match key {
            Key::Submit => {
                if self.password.is_empty() || self.status == Status::Checking {
                    return None;
                }
                self.status = Status::Checking;
                self.note.clear();
                return Some(self.password.take());
            }
            Key::Nothing => return None,
            Key::Text => self.password.insert(text),
            Key::Backspace => self.password.backspace(),
            Key::DeleteWord => self.password.delete_word(),
            Key::Clear => self.password.clear(),
        }
        // The note stays: a lockout still counts while they type.
        if self.status == Status::Failed && !self.password.is_empty() {
            self.status = Status::Idle;
        }
        None
    }

    /// A PAM module said something while it checks. The newest is the last
    /// line; one said again moves there.
    pub fn heard(&mut self, text: &str) {
        if self.status != Status::Checking {
            return;
        }
        let old = self.note.lines().filter(|l| !text.lines().any(|t| t == *l));
        let lines: Vec<&str> = old.chain(text.lines()).collect();
        self.note = lines[lines.len().saturating_sub(NOTE_LINES)..].join("\n");
    }

    pub fn failed(&mut self, note: String) {
        self.status = Status::Failed;
        self.note = note;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> Prompt {
        let mut p = Prompt::new();
        p.press(Key::Text, text);
        p
    }

    #[test]
    fn editing_goes_by_characters_and_words() {
        let mut p = Password::new();
        p.insert("häst ключ🔑");
        assert_eq!(p.chars(), 10);
        p.backspace();
        assert_eq!(&p.0[..], "häst ключ".as_bytes());
        p.backspace();
        assert_eq!(&p.0[..], "häst клю".as_bytes());
        p.insert("  ");
        p.delete_word();
        assert_eq!(&p.0[..], "häst ".as_bytes());
        p.delete_word();
        assert!(p.is_empty());
        p.backspace();
        p.delete_word();
        assert!(p.is_empty());
    }

    #[test]
    fn control_characters_are_not_text() {
        let mut p = Password::new();
        p.insert("a\r\n\0\u{8}\u{1b}\u{7f}b");
        assert_eq!(&p.0[..], b"ab");
    }

    #[test]
    fn it_never_moves_and_never_overflows() {
        let mut p = Password::new();
        let at = p.0.as_ptr();
        for _ in 0..600 {
            p.insert("x");
        }
        assert_eq!((p.0.len(), p.0.as_ptr()), (MAX, at));
        p.backspace();
        p.insert("é");
        assert_eq!(p.0.len(), MAX - 1, "half a character is not kept");
    }

    #[test]
    fn deleted_bytes_are_zeroed() {
        let mut p = Password::new();
        p.insert("secret");
        p.backspace();
        p.delete_word();
        // SAFETY: the allocation holds MAX bytes, and these were written.
        let was = unsafe { std::slice::from_raw_parts(p.0.as_ptr(), 6) };
        assert_eq!(was, [0; 6]);
    }

    #[test]
    fn keys_edit_submit_or_type() {
        let plain = |s| key(s, false, false);
        assert_eq!(plain(Keysym::Return), Key::Submit);
        assert_eq!(plain(Keysym::KP_Enter), Key::Submit);
        assert_eq!(plain(Keysym::BackSpace), Key::Backspace);
        assert_eq!(plain(Keysym::Escape), Key::Clear);
        assert_eq!(plain(Keysym::u), Key::Text);
        assert_eq!(key(Keysym::u, true, false), Key::Clear);
        assert_eq!(key(Keysym::w, true, false), Key::DeleteWord);
        assert_eq!(key(Keysym::BackSpace, true, false), Key::DeleteWord);
        assert_eq!(key(Keysym::c, true, false), Key::Nothing);
        assert_eq!(key(Keysym::l, false, true), Key::Nothing);
    }

    #[test]
    fn an_empty_password_is_never_checked() {
        let mut p = Prompt::new();
        assert!(p.press(Key::Submit, "").is_none());
        assert_eq!(p.status, Status::Idle);
        let mut p = typed("abc");
        p.press(Key::Clear, "");
        assert!(p.press(Key::Submit, "").is_none(), "Escape empties it");
    }

    #[test]
    fn one_password_is_checked_at_a_time() {
        let mut p = typed("one");
        assert_eq!(p.press(Key::Submit, "").as_deref().map(Vec::as_slice), Some(&b"one"[..]));
        assert_eq!(p.status, Status::Checking);
        assert!(p.password.is_empty());
        p.press(Key::Text, "two");
        assert!(p.press(Key::Submit, "").is_none());
        assert_eq!(p.status, Status::Checking);
        p.failed("locked for 10 minutes".into());
        assert_eq!(p.password.chars(), 3, "what was typed meanwhile stays");
        assert!(p.press(Key::Submit, "").is_some());
    }

    #[test]
    fn what_pam_says_shows_only_while_it_checks() {
        let mut p = typed("one");
        p.heard("too early");
        assert_eq!(p.note, "");
        p.press(Key::Submit, "");
        p.heard("Touch the key");
        p.heard("Too short");
        p.heard("Touch the key");
        assert_eq!(p.note, "Too short\nTouch the key");
        assert_eq!(p.status, Status::Checking);
        p.heard("1\n2\n3\n4\n5");
        assert_eq!(p.note, "2\n3\n4\n5");
        p.failed("Wrong password".into());
        p.heard("too late");
        assert_eq!(p.note, "Wrong password");
    }

    #[test]
    fn typing_clears_the_failure_but_not_what_pam_said() {
        let mut p = typed("one");
        p.press(Key::Submit, "");
        p.failed("locked for 10 minutes".into());
        p.press(Key::Backspace, "");
        assert_eq!(p.status, Status::Failed);
        p.press(Key::Text, "t");
        assert_eq!(p.status, Status::Idle);
        assert_eq!(p.note, "locked for 10 minutes");
        p.press(Key::Submit, "");
        assert!(p.note.is_empty());
    }
}
