//! Keyboard input. On the device we read the keyboard via evdev and grab it
//! exclusively while the app is open; in the simulator keys come from the window.

use super::UiMsg;
use evdev::KeyCode as K;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    Delete,
    Esc,
    Tab,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl KeyEvent {
    pub fn char(&self) -> Option<char> {
        match self.key {
            Key::Char(c) if !self.ctrl && !self.alt => Some(c),
            _ => None,
        }
    }
}

/// A parsed hotkey such as "ctrl+alt+k".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub key: Key,
}

impl Hotkey {
    pub fn parse(s: &str) -> Option<Self> {
        let mut hk = Hotkey { ctrl: false, alt: false, key: Key::Esc };
        let mut key = None;
        for part in s.split('+').map(|p| p.trim().to_ascii_lowercase()) {
            match part.as_str() {
                "ctrl" | "control" => hk.ctrl = true,
                "alt" | "opt" => hk.alt = true,
                "esc" => key = Some(Key::Esc),
                "tab" => key = Some(Key::Tab),
                "enter" => key = Some(Key::Enter),
                p if p.chars().count() == 1 => key = p.chars().next().map(Key::Char),
                _ => return None,
            }
        }
        hk.key = key?;
        Some(hk)
    }

    pub fn matches(&self, e: &KeyEvent) -> bool {
        let key = match e.key {
            Key::Char(c) => Key::Char(c.to_ascii_lowercase()),
            k => k,
        };
        self.ctrl == e.ctrl && self.alt == e.alt && self.key == key
    }
}

#[derive(Default)]
struct Mods {
    shift: bool,
    ctrl: bool,
    alt: bool,
    func: bool,
}

/// US layout: (unshifted, shifted).
fn char_for(code: K) -> Option<(char, char)> {
    Some(match code {
        K::KEY_A => ('a', 'A'), K::KEY_B => ('b', 'B'), K::KEY_C => ('c', 'C'), K::KEY_D => ('d', 'D'),
        K::KEY_E => ('e', 'E'), K::KEY_F => ('f', 'F'), K::KEY_G => ('g', 'G'), K::KEY_H => ('h', 'H'),
        K::KEY_I => ('i', 'I'), K::KEY_J => ('j', 'J'), K::KEY_K => ('k', 'K'), K::KEY_L => ('l', 'L'),
        K::KEY_M => ('m', 'M'), K::KEY_N => ('n', 'N'), K::KEY_O => ('o', 'O'), K::KEY_P => ('p', 'P'),
        K::KEY_Q => ('q', 'Q'), K::KEY_R => ('r', 'R'), K::KEY_S => ('s', 'S'), K::KEY_T => ('t', 'T'),
        K::KEY_U => ('u', 'U'), K::KEY_V => ('v', 'V'), K::KEY_W => ('w', 'W'), K::KEY_X => ('x', 'X'),
        K::KEY_Y => ('y', 'Y'), K::KEY_Z => ('z', 'Z'),
        K::KEY_1 => ('1', '!'), K::KEY_2 => ('2', '@'), K::KEY_3 => ('3', '#'), K::KEY_4 => ('4', '$'),
        K::KEY_5 => ('5', '%'), K::KEY_6 => ('6', '^'), K::KEY_7 => ('7', '&'), K::KEY_8 => ('8', '*'),
        K::KEY_9 => ('9', '('), K::KEY_0 => ('0', ')'),
        K::KEY_MINUS => ('-', '_'), K::KEY_EQUAL => ('=', '+'), K::KEY_LEFTBRACE => ('[', '{'),
        K::KEY_RIGHTBRACE => (']', '}'), K::KEY_BACKSLASH => ('\\', '|'), K::KEY_SEMICOLON => (';', ':'),
        K::KEY_APOSTROPHE => ('\'', '"'), K::KEY_GRAVE => ('`', '~'), K::KEY_COMMA => (',', '<'),
        K::KEY_DOT => ('.', '>'), K::KEY_SLASH => ('/', '?'), K::KEY_SPACE => (' ', ' '),
        _ => return None,
    })
}

fn translate(code: K, m: &Mods) -> Option<Key> {
    // Cardputer-style Fn layer: Fn + ; . , / are arrows, Fn + ` is Esc, Fn + Backspace is Delete.
    if m.func {
        match code {
            K::KEY_SEMICOLON => return Some(Key::Up),
            K::KEY_DOT => return Some(Key::Down),
            K::KEY_COMMA => return Some(Key::Left),
            K::KEY_SLASH => return Some(Key::Right),
            K::KEY_GRAVE => return Some(Key::Esc),
            K::KEY_BACKSPACE => return Some(Key::Delete),
            _ => {}
        }
    }
    Some(match code {
        K::KEY_ENTER | K::KEY_KPENTER => Key::Enter,
        K::KEY_BACKSPACE => Key::Backspace,
        K::KEY_DELETE => Key::Delete,
        K::KEY_ESC => Key::Esc,
        K::KEY_TAB => Key::Tab,
        K::KEY_UP => Key::Up,
        K::KEY_DOWN => Key::Down,
        K::KEY_LEFT => Key::Left,
        K::KEY_RIGHT => Key::Right,
        K::KEY_HOME => Key::Home,
        K::KEY_END => Key::End,
        K::KEY_PAGEUP => Key::PageUp,
        K::KEY_PAGEDOWN => Key::PageDown,
        c => {
            let (lo, hi) = char_for(c)?;
            Key::Char(if m.shift { hi } else { lo })
        }
    })
}

fn find_keyboard(path: &str) -> Option<(std::path::PathBuf, evdev::Device)> {
    if !path.is_empty() {
        return evdev::Device::open(path).ok().map(|d| (path.into(), d));
    }
    evdev::enumerate().find(|(_, d)| {
        d.supported_keys().is_some_and(|k| k.contains(K::KEY_A) && k.contains(K::KEY_ENTER) && k.contains(K::KEY_SPACE))
    })
}

/// Read the keyboard on a thread, sending key presses to the UI. While `grab` is
/// set the device is grabbed so keys don't also reach the console.
pub fn spawn_evdev(path: String, tx: Sender<UiMsg>, grab: Arc<AtomicBool>) {
    std::thread::spawn(move || loop {
        let Some((p, mut dev)) = find_keyboard(&path) else {
            warn!("no keyboard found; retrying");
            std::thread::sleep(Duration::from_secs(5));
            continue;
        };
        info!("keyboard: {} ({})", dev.name().unwrap_or("?"), p.display());
        if let Err(e) = dev.set_nonblocking(true) {
            warn!("keyboard nonblocking: {e}");
        }
        let mut grabbed = false;
        let mut m = Mods::default();
        'dev: loop {
            let want = grab.load(Ordering::Relaxed);
            if want != grabbed {
                let r = if want { dev.grab() } else { dev.ungrab() };
                match r {
                    Ok(()) => grabbed = want,
                    Err(e) => warn!("keyboard grab={want}: {e}"),
                }
            }
            let mut pfd = libc::pollfd { fd: std::os::fd::AsRawFd::as_raw_fd(&dev), events: libc::POLLIN, revents: 0 };
            unsafe { libc::poll(&mut pfd, 1, 100) };
            match dev.fetch_events() {
                Ok(events) => {
                    for ev in events {
                        let evdev::EventSummary::Key(_, code, value) = ev.destructure() else { continue };
                        let down = value != 0;
                        match code {
                            K::KEY_LEFTSHIFT | K::KEY_RIGHTSHIFT => m.shift = down,
                            K::KEY_LEFTCTRL | K::KEY_RIGHTCTRL => m.ctrl = down,
                            K::KEY_LEFTALT | K::KEY_RIGHTALT | K::KEY_LEFTMETA | K::KEY_RIGHTMETA => m.alt = down,
                            K::KEY_FN => m.func = down,
                            _ if down => {
                                if let Some(key) = translate(code, &m) {
                                    let e = KeyEvent { key, ctrl: m.ctrl, alt: m.alt, shift: m.shift };
                                    if tx.send(UiMsg::Key(e)).is_err() {
                                        return;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => {
                    warn!("keyboard read error: {e}");
                    break 'dev;
                }
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_parse_and_match() {
        let hk = Hotkey::parse("ctrl+alt+k").unwrap();
        let mut e = KeyEvent { key: Key::Char('K'), ctrl: true, alt: true, shift: true };
        assert!(hk.matches(&e));
        e.alt = false;
        assert!(!hk.matches(&e));
        assert!(Hotkey::parse("ctrl+bogus").is_none());
    }

    #[test]
    fn fn_layer_arrows() {
        let m = Mods { func: true, ..Default::default() };
        assert_eq!(translate(K::KEY_SEMICOLON, &m), Some(Key::Up));
        assert_eq!(translate(K::KEY_A, &Mods { shift: true, ..Default::default() }), Some(Key::Char('A')));
    }
}
