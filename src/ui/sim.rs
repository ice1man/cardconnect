//! Desktop simulator: a 320×170 window (scaled ×3) standing in for the LCD.
//! When the app is closed it shows a fake console so toasts can be seen
//! overlaying "whatever is on screen".

use super::frame::{color, to_rgb888, Frame, H, SMALL, W};
use super::input::{Key, KeyEvent};
use super::{Backend, UiMsg};
use minifb::{InputCallback, KeyRepeat, Window, WindowOptions};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::Sender;

pub struct Sim {
    window: Window,
    screen: Frame,
    buf: Vec<u32>,
    chars: Rc<RefCell<Vec<char>>>,
}

struct Chars(Rc<RefCell<Vec<char>>>);

impl InputCallback for Chars {
    fn add_char(&mut self, uni_char: u32) {
        if let Some(c) = char::from_u32(uni_char).filter(|c| !c.is_control()) {
            self.0.borrow_mut().push(c);
        }
    }
}

impl Sim {
    pub fn new() -> anyhow::Result<Self> {
        let mut window = Window::new(
            "cardconnect — CardputerZero simulator",
            W as usize,
            H as usize,
            WindowOptions { scale: minifb::Scale::X4, ..WindowOptions::default() },
        )?;
        window.set_target_fps(60);
        let chars = Rc::new(RefCell::new(vec![]));
        window.set_input_callback(Box::new(Chars(chars.clone())));
        let mut screen = Frame::new(W, H);
        screen.clear_to(super::frame::rgb(0x000000));
        let console = [
            "Debian GNU/Linux cardputer tty1",
            "",
            "pi@cardputer:~$ ls",
            "Downloads  notes.txt  projects",
            "pi@cardputer:~$ _",
            "",
            "",
            "",
            "[simulator] ctrl+alt+k or F1: open app",
        ];
        for (i, l) in console.iter().enumerate() {
            screen.text(2, 2 + i as i32 * 11, l, SMALL, if l.starts_with('[') { color::DIM } else { super::frame::rgb(0xb0b0b0) });
        }
        let mut s = Sim { window, screen, buf: vec![0; (W * H) as usize], chars };
        s.present();
        Ok(s)
    }

    fn present(&mut self) {
        for (d, s) in self.buf.iter_mut().zip(&self.screen.px) {
            *d = to_rgb888(*s);
        }
        let _ = self.window.update_with_buffer(&self.buf, W as usize, H as usize);
    }

    /// Process window events; send key presses to the UI. Returns false when closed.
    fn pump_events(&mut self, tx: &Sender<UiMsg>) -> bool {
        self.window.update();
        if !self.window.is_open() {
            return false;
        }
        use minifb::Key as M;
        let ctrl = self.window.is_key_down(M::LeftCtrl) || self.window.is_key_down(M::RightCtrl);
        let alt = self.window.is_key_down(M::LeftAlt) || self.window.is_key_down(M::RightAlt);
        let shift = self.window.is_key_down(M::LeftShift) || self.window.is_key_down(M::RightShift);
        let typed: Vec<char> = std::mem::take(&mut *self.chars.borrow_mut());
        for k in self.window.get_keys_pressed(KeyRepeat::Yes) {
            let key = match k {
                M::Enter | M::NumPadEnter => Key::Enter,
                M::Backspace => Key::Backspace,
                M::Delete => Key::Delete,
                M::Escape => Key::Esc,
                M::Tab => Key::Tab,
                M::Up => Key::Up,
                M::Down => Key::Down,
                M::Left => Key::Left,
                M::Right => Key::Right,
                M::Home => Key::Home,
                M::End => Key::End,
                M::PageUp => Key::PageUp,
                M::PageDown => Key::PageDown,
                M::F1 => {
                    let _ = tx.send(UiMsg::Toggle);
                    continue;
                }
                // Letters with ctrl/alt don't produce typed chars; synthesize them.
                k if (ctrl || alt) && (k as u32) >= (M::A as u32) && (k as u32) <= (M::Z as u32) => {
                    Key::Char((b'a' + (k as u32 - M::A as u32) as u8) as char)
                }
                _ => continue,
            };
            let _ = tx.send(UiMsg::Key(KeyEvent { key, ctrl, alt, shift }));
        }
        if !ctrl && !alt {
            for c in typed {
                let _ = tx.send(UiMsg::Key(KeyEvent { key: Key::Char(c), ctrl, alt, shift }));
            }
        }
        true
    }
}

impl Backend for Sim {
    fn blit(&mut self, f: &Frame, x: u32, y: u32) {
        for row in 0..f.h.min(H.saturating_sub(y)) {
            for col in 0..f.w.min(W.saturating_sub(x)) {
                self.screen.px[((y + row) * W + x + col) as usize] = f.px[(row * f.w + col) as usize];
            }
        }
        self.present();
    }

    fn save(&mut self, x: u32, y: u32, w: u32, h: u32) -> Box<dyn std::any::Any> {
        Box::new((x, y, self.screen.region(x, y, w, h)))
    }

    fn restore(&mut self, saved: Box<dyn std::any::Any>) {
        if let Ok(s) = saved.downcast::<(u32, u32, Frame)>() {
            let (x, y, f) = *s;
            self.blit(&f, x, y);
        }
    }

    fn pump(&mut self, tx: &Sender<UiMsg>) -> bool {
        self.pump_events(tx)
    }

    fn tick(&self) -> std::time::Duration {
        std::time::Duration::from_millis(16)
    }
}
