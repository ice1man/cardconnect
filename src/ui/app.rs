//! The full-screen app: a stack of views driven by the Cardputer keyboard.

use super::frame::{self, color, ellipsize, short_date, wrap, Frame, BOLD, CW, FONT, H, LINE, SMALL, W};
use super::input::{Key, KeyEvent};
use crate::core::{Cmd, Core, Request};
use crate::plugins::mousepad::special;
use crate::state::{Device, PairState, State};
use embedded_graphics::pixelcolor::Rgb565;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const TOP: i32 = 16;
const FOOT: i32 = H as i32 - 12;
const COLS: usize = (W as usize - 8) / CW as usize;

#[derive(PartialEq, Eq, Debug)]
pub enum Outcome {
    Stay,
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Notifs,
    Messages,
    Media,
    Keyboard,
    Clipboard,
    SendFile,
    Transfers,
    Ping,
    Ring,
    Devices,
}

const HOME: &[(Item, &str, char)] = &[
    (Item::Notifs, "Notifications", 'n'),
    (Item::Messages, "Messages", 'm'),
    (Item::Media, "Media", 'p'),
    (Item::Keyboard, "Remote keyboard", 'k'),
    (Item::Clipboard, "Clipboard", 'c'),
    (Item::SendFile, "Send file", 'f'),
    (Item::Transfers, "Transfers", 't'),
    (Item::Ping, "Ping phone", 'i'),
    (Item::Ring, "Ring phone", 'r'),
    (Item::Devices, "Devices", 'd'),
];

enum View {
    Home,
    Notifs,
    Notif(String),
    Convs,
    Thread { thread: i64, addresses: Vec<String> },
    Media,
    Keyboard { echo: String },
    Clipboard,
    Files { dir: PathBuf, entries: Vec<(String, bool)>, hidden: bool },
    Transfers,
    Devices,
}

struct Nav {
    view: View,
    sel: usize,
}

#[derive(Clone)]
enum Purpose {
    Reply { reply_id: String },
    Sms { addresses: Vec<String> },
    Number,
    Clipboard,
}

struct Edit {
    purpose: Purpose,
    text: String,
    cur: usize,
}

impl Edit {
    fn new(purpose: Purpose, text: String) -> Self {
        let cur = text.chars().count();
        Edit { purpose, text, cur }
    }

    fn byte(&self, ci: usize) -> usize {
        self.text.char_indices().nth(ci).map(|(i, _)| i).unwrap_or(self.text.len())
    }

    /// Returns true if the key was consumed.
    fn key(&mut self, k: &KeyEvent) -> bool {
        let len = self.text.chars().count();
        match k.key {
            Key::Char(c) if !k.ctrl && !k.alt => {
                let b = self.byte(self.cur);
                self.text.insert(b, c);
                self.cur += 1;
            }
            Key::Backspace if self.cur > 0 => {
                let b = self.byte(self.cur - 1);
                self.text.remove(b);
                self.cur -= 1;
            }
            Key::Delete if self.cur < len => {
                let b = self.byte(self.cur);
                self.text.remove(b);
            }
            Key::Left => self.cur = self.cur.saturating_sub(1),
            Key::Right => self.cur = (self.cur + 1).min(len),
            Key::Home => self.cur = 0,
            Key::End => self.cur = len,
            Key::Char('u') if k.ctrl => {
                self.text.clear();
                self.cur = 0;
            }
            Key::Backspace | Key::Delete => {}
            _ => return false,
        }
        true
    }

    fn draw(&self, f: &mut Frame, y: i32, label: &str) {
        f.fill(0, y, W, 14, color::PANEL);
        let x = f.text(4, y + 1, label, BOLD, color::ACCENT) + CW;
        let room = ((W as i32 - x - 4) / CW) as usize;
        let start = self.cur.saturating_sub(room.saturating_sub(1));
        let shown: String = self.text.chars().skip(start).take(room).collect();
        f.text(x, y + 1, &shown, FONT, color::FG);
        let cx = x + (self.cur - start) as i32 * CW;
        f.fill(cx, y + 1, 1, 12, color::ACCENT);
    }
}

pub struct App {
    core: Arc<Core>,
    stack: Vec<Nav>,
    edit: Option<Edit>,
    flash: Option<(String, Instant)>,
    scroll: usize,
}

impl App {
    pub fn new(core: Arc<Core>) -> Self {
        App { core, stack: vec![Nav { view: View::Home, sel: 0 }], edit: None, flash: None, scroll: 0 }
    }

    pub fn on_open(&mut self, from_toast: bool) {
        self.edit = None;
        self.stack.truncate(1);
        self.stack[0].sel = 0;
        if from_toast {
            self.push(View::Notifs);
        }
    }

    fn top(&mut self) -> &mut Nav {
        self.stack.last_mut().unwrap()
    }

    fn push(&mut self, view: View) {
        self.scroll = 0;
        self.stack.push(Nav { view, sel: 0 });
    }

    fn pop(&mut self) -> Outcome {
        self.scroll = 0;
        if let Some(Nav { view: View::Thread { .. }, .. }) = self.stack.last() {
            self.cmd(Cmd::SmsCloseThread);
        }
        if self.stack.len() > 1 {
            self.stack.pop();
            Outcome::Stay
        } else {
            Outcome::Close
        }
    }

    fn say(&mut self, s: impl Into<String>) {
        self.flash = Some((s.into(), Instant::now()));
    }

    fn cmd(&mut self, c: Cmd) -> bool {
        self.cmd_to(None, c)
    }

    fn cmd_to(&mut self, device: Option<String>, c: Cmd) -> bool {
        match self.core.command(Request { device, cmd: c }) {
            Ok(()) => true,
            Err(e) => {
                self.say(e);
                false
            }
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.core.state.lock().unwrap()
    }

    /// Number of rows in the current list view (for selection bounds).
    fn list_len(&self) -> usize {
        let st = self.state();
        let dev = st.active_device();
        match &self.stack.last().unwrap().view {
            View::Home => HOME.len(),
            View::Notifs => dev.map_or(0, |d| d.notifications.len()),
            View::Convs => dev.map_or(0, |d| d.conversations.len()),
            View::Files { entries, .. } => entries.len(),
            View::Transfers => st.transfers.len(),
            View::Devices => st.devices.len(),
            _ => 0,
        }
    }

    // ------------------------------------------------------------------ keys

    pub fn key(&mut self, k: KeyEvent) -> Outcome {
        // A pending pair request takes over the keyboard.
        let incoming = self.state().devices.values().find(|d| matches!(d.pair, PairState::Incoming { .. })).map(|d| d.id.clone());
        if let Some(id) = incoming {
            match k.key {
                Key::Char('y') | Key::Enter => {
                    self.cmd_to(Some(id), Cmd::AcceptPair);
                }
                Key::Char('n') | Key::Esc => {
                    self.cmd_to(Some(id), Cmd::RejectPair);
                }
                _ => {}
            }
            return Outcome::Stay;
        }

        if let Some(edit) = &mut self.edit {
            match k.key {
                Key::Esc => self.edit = None,
                Key::Enter => {
                    let e = self.edit.take().unwrap();
                    self.submit(e);
                }
                _ => {
                    edit.key(&k);
                }
            }
            return Outcome::Stay;
        }

        // Remote keyboard forwards everything except Esc.
        if let View::Keyboard { .. } = self.top().view {
            if k.key == Key::Esc && !k.alt {
                return self.pop();
            }
            self.forward_key(k);
            return Outcome::Stay;
        }
        // Message threads always have a compose line.
        if let View::Thread { addresses, .. } = &self.top().view {
            let addresses = addresses.clone();
            match k.key {
                Key::Esc => return self.pop(),
                Key::Up => self.scroll += 1,
                Key::Down => self.scroll = self.scroll.saturating_sub(1),
                Key::Char(_) => {
                    let mut e = Edit::new(Purpose::Sms { addresses }, String::new());
                    e.key(&k);
                    self.edit = Some(e);
                }
                _ => {}
            }
            return Outcome::Stay;
        }

        let len = self.list_len();
        match k.key {
            Key::Esc | Key::Backspace if !matches!(self.top().view, View::Files { .. }) || k.key == Key::Esc => {
                return self.pop();
            }
            Key::Up => {
                let n = self.top();
                n.sel = n.sel.saturating_sub(1);
                self.scroll = self.scroll.saturating_sub(1);
                return Outcome::Stay;
            }
            Key::Down => {
                let n = self.top();
                n.sel = (n.sel + 1).min(len.saturating_sub(1));
                self.scroll += 1;
                return Outcome::Stay;
            }
            Key::PageUp => {
                let n = self.top();
                n.sel = n.sel.saturating_sub(5);
                return Outcome::Stay;
            }
            Key::PageDown => {
                let n = self.top();
                n.sel = (n.sel + 5).min(len.saturating_sub(1));
                return Outcome::Stay;
            }
            _ => {}
        }
        self.view_key(k);
        Outcome::Stay
    }

    fn open_item(&mut self, item: Item) {
        match item {
            Item::Notifs => {
                self.cmd(Cmd::NotifRefresh);
                self.push(View::Notifs);
            }
            Item::Messages => {
                self.cmd(Cmd::SmsConversations);
                self.push(View::Convs);
            }
            Item::Media => {
                self.cmd(Cmd::MediaRefresh);
                self.push(View::Media);
            }
            Item::Keyboard => self.push(View::Keyboard { echo: String::new() }),
            Item::Clipboard => self.push(View::Clipboard),
            Item::SendFile => {
                let dir = dirs::home_dir().unwrap_or_else(|| "/".into());
                self.push(files_view(dir, false));
            }
            Item::Transfers => self.push(View::Transfers),
            Item::Ping => {
                if self.cmd(Cmd::Ping { message: None }) {
                    self.say("Ping sent");
                }
            }
            Item::Ring => {
                if self.cmd(Cmd::Ring) {
                    self.say("Ringing phone");
                }
            }
            Item::Devices => {
                self.cmd(Cmd::Announce);
                self.push(View::Devices);
            }
        }
    }

    fn view_key(&mut self, k: KeyEvent) {
        let sel = self.top().sel;
        let ch = k.char();
        match &self.top().view {
            View::Home => {
                let item = match (k.key, ch) {
                    (Key::Enter, _) => HOME.get(sel).map(|h| h.0),
                    (_, Some(c)) => HOME.iter().find(|h| h.2 == c).map(|h| h.0),
                    _ => None,
                };
                if let Some(i) = item {
                    self.open_item(i);
                }
            }
            View::Notifs => {
                let id = self.state().active_device().and_then(|d| d.notifications.get(sel)).map(|n| n.id.clone());
                match (k.key, ch, id) {
                    (Key::Enter, _, Some(id)) => self.push(View::Notif(id)),
                    (_, Some('d'), Some(id)) => {
                        self.cmd(Cmd::NotifDismiss { id });
                    }
                    (_, Some('r'), _) => {
                        self.cmd(Cmd::NotifRefresh);
                    }
                    _ => {}
                }
            }
            View::Notif(id) => {
                let id = id.clone();
                let n = self.state().active_device().and_then(|d| d.notifications.iter().find(|n| n.id == id).cloned());
                let Some(n) = n else { return };
                match (k.key, ch) {
                    (_, Some('d')) | (Key::Delete, _) if n.dismissable => {
                        self.cmd(Cmd::NotifDismiss { id });
                        self.pop();
                    }
                    (_, Some('r')) | (Key::Enter, _) if n.reply_id.is_some() => {
                        self.edit = Some(Edit::new(Purpose::Reply { reply_id: n.reply_id.clone().unwrap() }, String::new()));
                    }
                    (_, Some(c @ '1'..='9')) => {
                        if let Some(a) = n.actions.get(c as usize - '1' as usize) {
                            if self.cmd(Cmd::NotifAction { id, action: a.clone() }) {
                                self.say(format!("Sent \"{a}\""));
                            }
                        }
                    }
                    _ => {}
                }
            }
            View::Convs => {
                let conv = self.state().active_device().and_then(|d| d.conversations.get(sel).cloned());
                match (k.key, ch) {
                    (Key::Enter, _) => {
                        if let Some(c) = conv {
                            self.cmd(Cmd::SmsThread { thread: c.thread });
                            self.push(View::Thread { thread: c.thread, addresses: c.addresses });
                        }
                    }
                    (_, Some('n')) => self.edit = Some(Edit::new(Purpose::Number, String::new())),
                    (_, Some('r')) => {
                        self.cmd(Cmd::SmsConversations);
                    }
                    _ => {}
                }
            }
            View::Media => {
                let c = |a: &str| Cmd::Media { action: a.into() };
                let vol = self.state().active_device().and_then(|d| d.current_player()).map(|p| p.volume).unwrap_or(50);
                let cmd = match (k.key, ch) {
                    (Key::Enter, _) | (_, Some(' ')) => Some(c("PlayPause")),
                    (Key::Left, _) | (_, Some('b')) => Some(c("Previous")),
                    (Key::Right, _) | (_, Some('n')) => Some(c("Next")),
                    (_, Some('s')) => Some(c("Stop")),
                    (_, Some('+' | '=')) => Some(Cmd::MediaVolume { volume: vol + 5 }),
                    (_, Some('-')) => Some(Cmd::MediaVolume { volume: vol - 5 }),
                    (_, Some('r')) => Some(Cmd::MediaRefresh),
                    (Key::Tab, _) => {
                        let st = self.state();
                        st.active_device().and_then(|d| {
                            let names: Vec<&String> = d.players.keys().collect();
                            let i = names.iter().position(|n| Some(*n) == d.player.as_ref()).map_or(0, |i| (i + 1) % names.len().max(1));
                            names.get(i).map(|n| Cmd::MediaSelect { player: (*n).clone() })
                        })
                    }
                    _ => None,
                };
                if let Some(c) = cmd {
                    self.cmd(c);
                }
            }
            View::Clipboard => match ch {
                Some('s') => {
                    if self.cmd(Cmd::SendClipboard { text: None }) {
                        self.say("Clipboard sent to phone");
                    }
                }
                Some('e') => {
                    let t = self.state().clipboard.clone();
                    self.edit = Some(Edit::new(Purpose::Clipboard, t));
                }
                Some('n') => self.edit = Some(Edit::new(Purpose::Clipboard, String::new())),
                _ if k.key == Key::Enter => {
                    if self.cmd(Cmd::SendClipboard { text: None }) {
                        self.say("Clipboard sent to phone");
                    }
                }
                _ => {}
            },
            View::Files { dir, entries, hidden } => {
                let (dir, hidden) = (dir.clone(), *hidden);
                let entry = entries.get(sel).cloned();
                match (k.key, ch) {
                    (Key::Enter, _) => match entry {
                        Some((name, true)) => {
                            let next = if name == ".." { dir.parent().map(PathBuf::from).unwrap_or(dir.clone()) } else { dir.join(&name) };
                            *self.top() = Nav { view: files_view(next, hidden), sel: 0 };
                        }
                        Some((name, false)) => {
                            let path = dir.join(&name).to_string_lossy().to_string();
                            if self.cmd(Cmd::ShareFile { path }) {
                                self.say(format!("Sending {name}"));
                                self.stack.pop();
                                self.push(View::Transfers);
                            }
                        }
                        None => {}
                    },
                    (Key::Backspace, _) | (Key::Left, _) => {
                        let up = dir.parent().map(PathBuf::from).unwrap_or(dir.clone());
                        *self.top() = Nav { view: files_view(up, hidden), sel: 0 };
                    }
                    (_, Some('.')) => *self.top() = Nav { view: files_view(dir, !hidden), sel: 0 },
                    _ => {}
                }
            }
            View::Devices => {
                let dev = self.state().devices.values().nth(sel).cloned();
                let Some(d) = dev else {
                    if ch == Some('r') {
                        self.cmd(Cmd::Announce);
                    }
                    return;
                };
                let id = Some(d.id.clone());
                match (k.key, ch) {
                    (Key::Enter, _) => match d.pair {
                        PairState::Paired => {
                            if self.cmd_to(id, Cmd::SetActive) {
                                self.say(format!("Using {}", d.name));
                            }
                        }
                        PairState::Unpaired => {
                            if self.cmd_to(id, Cmd::Pair) {
                                self.say("Pair request sent; accept it on the phone");
                            }
                        }
                        _ => {}
                    },
                    (_, Some('u')) if d.paired() => {
                        if self.cmd_to(id, Cmd::Unpair) {
                            self.say(format!("Unpaired {}", d.name));
                        }
                    }
                    (_, Some('r')) => {
                        self.cmd(Cmd::Announce);
                        self.say("Looking for devices");
                    }
                    _ => {}
                }
            }
            View::Transfers | View::Thread { .. } | View::Keyboard { .. } => {}
        }
    }

    fn submit(&mut self, e: Edit) {
        let text = e.text.trim().to_string();
        match e.purpose {
            Purpose::Reply { reply_id } if !text.is_empty() => {
                if self.cmd(Cmd::NotifReply { reply_id, text }) {
                    self.say("Reply sent");
                }
            }
            Purpose::Sms { addresses } if !text.is_empty() => {
                if self.cmd(Cmd::SmsSend { addresses, text }) {
                    self.say("Message sent");
                    // Ask for the thread again so the sent message shows up.
                    if let View::Thread { thread, .. } = self.top().view {
                        if thread >= 0 {
                            self.cmd(Cmd::SmsThread { thread });
                        }
                    }
                }
            }
            Purpose::Number if !text.is_empty() => {
                self.push(View::Thread { thread: -1, addresses: vec![text] });
            }
            Purpose::Clipboard => {
                if self.cmd(Cmd::SendClipboard { text: Some(e.text) }) {
                    self.say("Clipboard sent to phone");
                }
            }
            _ => {}
        }
    }

    fn forward_key(&mut self, k: KeyEvent) {
        let (key, sp) = match k.key {
            Key::Char(c) => (Some(c.to_string()), None),
            Key::Enter => (None, Some(special::ENTER)),
            Key::Backspace => (None, Some(special::BACKSPACE)),
            Key::Delete => (None, Some(special::DELETE)),
            Key::Esc => (None, Some(special::ESCAPE)),
            Key::Tab => (None, Some(special::TAB)),
            Key::Up => (None, Some(special::UP)),
            Key::Down => (None, Some(special::DOWN)),
            Key::Left => (None, Some(special::LEFT)),
            Key::Right => (None, Some(special::RIGHT)),
            Key::Home => (None, Some(special::HOME)),
            Key::End => (None, Some(special::END)),
            Key::PageUp => (None, Some(special::PAGE_UP)),
            Key::PageDown => (None, Some(special::PAGE_DOWN)),
        };
        let ok = self.cmd(Cmd::Key { key: key.clone(), special: sp, ctrl: k.ctrl, alt: k.alt, shift: k.shift && sp.is_some() });
        if let (true, View::Keyboard { echo }) = (ok, &mut self.top().view) {
            match (k.key, key) {
                (Key::Backspace, _) => {
                    echo.pop();
                }
                (Key::Enter, _) => echo.push('\n'),
                (_, Some(s)) if !k.ctrl && !k.alt => echo.push_str(&s),
                _ => {}
            }
            if echo.len() > 400 {
                let cut = echo.len() - 400;
                let cut = (cut..echo.len()).find(|i| echo.is_char_boundary(*i)).unwrap_or(0);
                echo.drain(..cut);
            }
        }
    }

    // ------------------------------------------------------------------ drawing

    pub fn draw(&mut self, f: &mut Frame) {
        if self.flash.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(3)) {
            self.flash = None;
        }
        f.clear_to(color::BG);
        let core = self.core.clone();
        let st = core.state.lock().unwrap();
        let dev = st.active_device();
        let nav = self.stack.last().unwrap();
        let (title, hints) = self.draw_view(f, &st, dev, nav);
        self.draw_status(f, &st, dev, title);
        match &self.flash {
            Some((msg, _)) => {
                f.fill(0, FOOT, W, 12, color::PANEL);
                f.text_fit(4, FOOT + 1, msg, 52, SMALL, color::ACCENT);
            }
            None => {
                f.text_fit(4, FOOT + 1, hints, 52, SMALL, color::DIM);
            }
        }
        if let Some(e) = &self.edit {
            let label = match &e.purpose {
                Purpose::Reply { .. } => "Reply:",
                Purpose::Sms { .. } => "SMS:",
                Purpose::Number => "To:",
                Purpose::Clipboard => "Copy:",
            };
            e.draw(f, FOOT - 15, label);
            f.fill(0, FOOT, W, 12, color::BG);
            f.text(4, FOOT + 1, "enter send  esc cancel  ctrl+u clear", SMALL, color::DIM);
        }
        if let Some(d) = st.devices.values().find(|d| matches!(d.pair, PairState::Incoming { .. })) {
            draw_pair_dialog(f, d);
        }
    }

    fn draw_status(&self, f: &mut Frame, st: &State, dev: Option<&Device>, title: &str) {
        f.fill(0, 0, W, 14, color::PANEL);
        f.text_fit(4, 1, title, 22, BOLD, color::FG);
        let mut right = String::new();
        if let Some(d) = dev {
            right.push_str(&ellipsize(&d.name, 14));
            if let Some((pct, charging)) = d.battery {
                right.push_str(&format!(" {pct}%{}", if charging { "+" } else { "" }));
            }
        } else {
            right.push_str(&ellipsize(&st.our_name, 14));
        }
        right.push(' ');
        right.push_str(&frame::clock(crate::proto::packet::now_ms()));
        f.text_right(W as i32 - 4, 1, &right, FONT, color::DIM);
        let dot = match dev {
            Some(d) if d.connected => color::OK,
            Some(_) => color::WARN,
            None => color::BAD,
        };
        let w = right.chars().count() as i32 * CW;
        f.fill(W as i32 - 4 - w - 8, 5, 4, 4, dot);
    }

    fn draw_view(&self, f: &mut Frame, st: &State, dev: Option<&Device>, nav: &Nav) -> (&'static str, &'static str) {
        let sel = nav.sel;
        match &nav.view {
            View::Home => {
                let rows: Vec<Row> = HOME
                    .iter()
                    .map(|(item, label, key)| {
                        let right = match (item, dev) {
                            (Item::Notifs, Some(d)) if !d.notifications.is_empty() => d.notifications.len().to_string(),
                            (Item::Messages, Some(d)) => d.conversations.iter().filter(|c| !c.read).count().to_string().replace('0', ""),
                            (Item::Media, Some(d)) => d.current_player().map(|p| ellipsize(&p.title, 24)).unwrap_or_default(),
                            (Item::Transfers, _) => st.transfers.iter().filter(|t| !t.finished).count().to_string().replace('0', ""),
                            (Item::Devices, _) => st.devices.len().to_string(),
                            _ => String::new(),
                        };
                        Row::one(format!("{key}  {label}"), right)
                    })
                    .collect();
                list(f, &rows, sel, 1);
                ("cardconnect", "enter open  letter shortcut  esc close")
            }
            View::Notifs => {
                let Some(d) = dev else { return no_device(f, "Notifications") };
                if d.notifications.is_empty() {
                    empty(f, "No notifications");
                }
                let rows: Vec<Row> = d
                    .notifications
                    .iter()
                    .map(|n| Row {
                        a: if n.title.is_empty() { n.app.clone() } else { format!("{}: {}", n.app, n.title) },
                        right: short_date(n.time),
                        b: Some(n.text.clone()),
                        color: None,
                    })
                    .collect();
                list(f, &rows, sel, 2);
                ("Notifications", "enter open  d dismiss  r refresh")
            }
            View::Notif(id) => {
                let Some(n) = dev.and_then(|d| d.notifications.iter().find(|n| &n.id == id)) else {
                    empty(f, "Notification dismissed");
                    return ("Notification", "esc back");
                };
                let mut y = TOP + 2;
                f.text_fit(4, y, &n.app, 30, SMALL, color::ACCENT);
                f.text_right(W as i32 - 4, y, &short_date(n.time), SMALL, color::DIM);
                y += 11;
                for l in wrap(&n.title, COLS).iter().take(2) {
                    f.text(4, y, l, BOLD, color::FG);
                    y += LINE;
                }
                let mut lines = wrap(&n.text, COLS);
                if !n.actions.is_empty() {
                    lines.push(String::new());
                    let acts: Vec<String> = n.actions.iter().enumerate().take(9).map(|(i, a)| format!("[{}] {a}", i + 1)).collect();
                    lines.extend(wrap(&acts.join("  "), COLS));
                }
                let room = ((FOOT - 16 - y) / LINE).max(1) as usize;
                let start = self.scroll.min(lines.len().saturating_sub(room));
                for l in lines.iter().skip(start).take(room) {
                    f.text(4, y, l, FONT, color::FG);
                    y += LINE;
                }
                let hint = if n.reply_id.is_some() { "r reply  d dismiss  1-9 action  esc back" } else { "d dismiss  1-9 action  esc back" };
                ("Notification", hint)
            }
            View::Convs => {
                let Some(d) = dev else { return no_device(f, "Messages") };
                if d.conversations.is_empty() {
                    empty(f, "No conversations yet (r to refresh)");
                }
                let rows: Vec<Row> = d
                    .conversations
                    .iter()
                    .map(|m| Row {
                        a: m.addresses.join(", "),
                        right: short_date(m.date),
                        b: Some(format!("{}{}", if m.outgoing { "You: " } else { "" }, m.body)),
                        color: (!m.read).then_some(color::ACCENT),
                    })
                    .collect();
                list(f, &rows, sel, 2);
                ("Messages", "enter open  n new  r refresh")
            }
            View::Thread { thread, addresses } => {
                let msgs = dev.and_then(|d| d.thread.as_ref()).filter(|(t, _)| t == thread).map(|(_, m)| m.as_slice()).unwrap_or(&[]);
                f.text_fit(4, TOP, &addresses.join(", "), COLS, SMALL, color::ACCENT);
                draw_thread(f, msgs, self.scroll, TOP + 11, FOOT - 16);
                if self.edit.is_none() {
                    f.fill(0, FOOT - 15, W, 14, color::PANEL);
                    f.text(4, FOOT - 14, "type to reply...", FONT, color::DIM);
                }
                ("Conversation", "type + enter send  up/down scroll  esc back")
            }
            View::Media => {
                let Some(d) = dev else { return no_device(f, "Media") };
                let Some(p) = d.current_player() else {
                    empty(f, "Nothing playing on the phone");
                    return ("Media", "r refresh  esc back");
                };
                let mut y = TOP + 2;
                let n = d.players.len();
                f.text_fit(4, y, &format!("{}{}", p.name, if n > 1 { format!("  (tab: {n} players)") } else { String::new() }), COLS, SMALL, color::ACCENT);
                y += 13;
                for l in wrap(if p.title.is_empty() { "Unknown title" } else { &p.title }, COLS / 2 * 2).iter().take(2) {
                    f.text_fit(4, y, l, COLS, BOLD, color::FG);
                    y += LINE;
                }
                f.text_fit(4, y, &p.artist, COLS, FONT, color::FG);
                y += LINE;
                f.text_fit(4, y, &p.album, COLS, FONT, color::DIM);
                y += LINE + 6;
                // Progress.
                let frac = if p.length_ms > 0 { (p.pos_ms as f32 / p.length_ms as f32).clamp(0.0, 1.0) } else { 0.0 };
                bar(f, 4, y, W - 8, frac, color::ACCENT);
                y += 6;
                f.text(4, y, &mmss(p.pos_ms), SMALL, color::DIM);
                f.text_right(W as i32 - 4, y, &mmss(p.length_ms), SMALL, color::DIM);
                f.text(W as i32 / 2 - 3 * CW, y, if p.playing { "> PLAY" } else { "|| PAUSE" }, SMALL, color::FG);
                y += 14;
                f.text(4, y, "vol", SMALL, color::DIM);
                bar(f, 30, y + 3, W - 34, p.volume as f32 / 100.0, color::OK);
                ("Media", "enter play/pause  </> prev/next  +/- vol")
            }
            View::Keyboard { echo } => {
                let Some(d) = dev else { return no_device(f, "Remote keyboard") };
                f.text_fit(4, TOP + 2, &format!("Typing on {}", d.name), COLS, BOLD, color::ACCENT);
                let lines = wrap(echo, COLS);
                let room = ((FOOT - TOP - 20) / LINE) as usize;
                let mut y = TOP + 18;
                for l in lines.iter().skip(lines.len().saturating_sub(room)) {
                    f.text(4, y, l, FONT, color::FG);
                    y += LINE;
                }
                ("Remote keyboard", "keys go to the phone  alt+esc sends esc  esc exit")
            }
            View::Clipboard => {
                let text = &st.clipboard;
                if text.is_empty() {
                    empty(f, "Clipboard is empty");
                } else {
                    let mut y = TOP + 2;
                    let room = ((FOOT - 18 - y) / LINE) as usize;
                    for l in wrap(text, COLS).iter().take(room) {
                        f.text(4, y, l, FONT, color::FG);
                        y += LINE;
                    }
                }
                ("Clipboard", "enter/s send to phone  e edit  n new")
            }
            View::Files { dir, entries, .. } => {
                f.text_fit(4, TOP, &dir.to_string_lossy(), COLS, SMALL, color::ACCENT);
                let rows: Vec<Row> = entries
                    .iter()
                    .map(|(n, is_dir)| Row::one(if *is_dir { format!("{n}/") } else { n.clone() }, String::new()))
                    .collect();
                list_at(f, &rows, sel, 1, TOP + 11);
                ("Send file", "enter open/send  bksp up  . hidden")
            }
            View::Transfers => {
                if st.transfers.is_empty() {
                    empty(f, "No transfers");
                }
                let rows: Vec<Row> = st
                    .transfers
                    .iter()
                    .rev()
                    .map(|t| {
                        let status = match (&t.error, t.finished) {
                            (Some(_), _) => "failed".to_string(),
                            (None, true) => "done".into(),
                            (None, false) if t.total > 0 => format!("{}%", t.done * 100 / t.total),
                            (None, false) => human(t.done),
                        };
                        Row {
                            a: format!("{} {}", if t.incoming { "<" } else { ">" }, t.name),
                            right: status,
                            b: Some(t.error.clone().unwrap_or_else(|| human(t.total))),
                            color: t.error.as_ref().map(|_| color::BAD),
                        }
                    })
                    .collect();
                list(f, &rows, sel, 2);
                ("Transfers", "esc back")
            }
            View::Devices => {
                if st.devices.is_empty() {
                    empty(f, "Searching... open KDE Connect on the phone");
                }
                let rows: Vec<Row> = st
                    .devices
                    .values()
                    .map(|d| {
                        let (status, c) = match (&d.pair, d.connected) {
                            (PairState::Paired, true) => ("paired, connected", color::OK),
                            (PairState::Paired, false) => ("paired, offline", color::DIM),
                            (PairState::Requested { .. }, _) => ("waiting for phone", color::WARN),
                            (PairState::Incoming { .. }, _) => ("wants to pair", color::WARN),
                            (PairState::Unpaired, _) => ("not paired", color::DIM),
                        };
                        let active = st.active.as_deref() == Some(&d.id);
                        let key = if matches!(d.pair, PairState::Requested { .. }) { format!("  key {}", d.verification_key) } else { String::new() };
                        Row {
                            a: format!("{}{}", if active { "* " } else { "" }, d.name),
                            right: d.dtype.clone(),
                            b: Some(format!("{status}{key}")),
                            color: Some(c),
                        }
                    })
                    .collect();
                list(f, &rows, sel, 2);
                ("Devices", "enter pair/use  u unpair  r rescan")
            }
        }
    }
}

fn files_view(dir: PathBuf, hidden: bool) -> View {
    let mut entries: Vec<(String, bool)> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    if !hidden && name.starts_with('.') {
                        return None;
                    }
                    let is_dir = e.metadata().map(|m| m.is_dir()).unwrap_or(false);
                    Some((name, is_dir))
                })
                .collect()
        })
        .unwrap_or_default();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    if dir.parent().is_some() {
        entries.insert(0, ("..".into(), true));
    }
    View::Files { dir, entries, hidden }
}

struct Row {
    a: String,
    right: String,
    b: Option<String>,
    color: Option<Rgb565>,
}

impl Row {
    fn one(a: String, right: String) -> Self {
        Row { a, right, b: None, color: None }
    }
}

fn list(f: &mut Frame, rows: &[Row], sel: usize, lines: i32) {
    list_at(f, rows, sel, lines, TOP);
}

/// Scrolling list with the selected row highlighted.
fn list_at(f: &mut Frame, rows: &[Row], sel: usize, lines: i32, top: i32) {
    let row_h = lines * LINE + 1;
    let visible = ((FOOT - 1 - top) / row_h).max(1) as usize;
    let first = sel.saturating_sub(visible - 1);
    for (i, r) in rows.iter().enumerate().skip(first).take(visible) {
        let y = top + (i - first) as i32 * row_h;
        if i == sel {
            f.fill(0, y, W, row_h as u32, color::SEL);
            f.fill(0, y, 2, row_h as u32, color::ACCENT);
        }
        let rw = r.right.chars().count();
        let max_a = COLS.saturating_sub(rw + 1);
        f.text_fit(5, y, &r.a, max_a, if lines > 1 { BOLD } else { FONT }, r.color.filter(|_| lines == 1).unwrap_or(color::FG));
        if !r.right.is_empty() {
            f.text_right(W as i32 - 4, y + 2, &r.right, SMALL, color::DIM);
        }
        if let Some(b) = &r.b {
            f.text_fit(5, y + LINE, b, COLS, FONT, r.color.unwrap_or(color::DIM));
        }
    }
    if rows.len() > visible {
        let track = (FOOT - 1 - top) as u32;
        let h = (track as usize * visible / rows.len()).max(4) as u32;
        let y = top + ((track - h) as usize * first / (rows.len() - visible)) as i32;
        f.fill(W as i32 - 2, y, 2, h, color::DIM);
    }
}

fn empty(f: &mut Frame, msg: &str) {
    let x = (W as i32 - msg.chars().count() as i32 * CW) / 2;
    f.text(x.max(4), H as i32 / 2 - 6, msg, FONT, color::DIM);
}

fn no_device(f: &mut Frame, title: &'static str) -> (&'static str, &'static str) {
    empty(f, "No paired device. Open Devices to pair.");
    (title, "esc back")
}

fn bar(f: &mut Frame, x: i32, y: i32, w: u32, frac: f32, c: Rgb565) {
    f.fill(x, y, w, 3, color::PANEL);
    f.fill(x, y, (w as f32 * frac.clamp(0.0, 1.0)) as u32, 3, c);
}

fn mmss(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

fn human(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1} GB", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1} MB", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.0} KB", n as f64 / 1024.0),
        n => format!("{n} B"),
    }
}

/// Chat bubbles, newest at the bottom; `scroll` counts lines up from the end.
fn draw_thread(f: &mut Frame, msgs: &[crate::state::Sms], scroll: usize, top: i32, bottom: i32) {
    if msgs.is_empty() {
        empty(f, "No messages");
        return;
    }
    let width = COLS * 3 / 4;
    // (text line, outgoing, first line of a bubble)
    let mut lines: Vec<(String, bool, bool)> = vec![];
    for m in msgs {
        let mut ls = wrap(&m.body, width - 2);
        ls.push(short_date(m.date));
        for (i, l) in ls.into_iter().enumerate() {
            lines.push((l, m.outgoing, i == 0));
        }
        lines.push((String::new(), m.outgoing, false));
    }
    let lh = 12;
    let room = ((bottom - top) / lh) as usize;
    let end = lines.len().saturating_sub(scroll.min(lines.len().saturating_sub(room)));
    let start = end.saturating_sub(room);
    let mut y = top;
    for (i, (l, out, _)) in lines[start..end].iter().enumerate() {
        let is_date = lines.get(start + i + 1).is_some_and(|n| n.0.is_empty()) && !l.is_empty();
        if !l.is_empty() {
            let bw = (width as i32) * CW;
            let x = if *out { W as i32 - 6 - bw } else { 4 };
            f.fill(x, y, bw as u32, lh as u32, if *out { color::BUBBLE_OUT } else { color::BUBBLE_IN });
            let font = if is_date { SMALL } else { FONT };
            f.text(x + CW, y, l, font, if is_date { color::DIM } else { color::FG });
        }
        y += lh;
    }
}

fn draw_pair_dialog(f: &mut Frame, d: &Device) {
    let (x, y, w, h) = (20, 36, W - 40, 96);
    f.fill(x, y, w, h, color::PANEL);
    f.outline(x, y, w, h, color::WARN);
    f.text(x + 8, y + 6, "Pair request", BOLD, color::WARN);
    f.text_fit(x + 8, y + 22, &d.name, 40, BOLD, color::FG);
    f.text(x + 8, y + 40, "Check the key matches the phone:", SMALL, color::DIM);
    f.text(x + 8, y + 54, &d.verification_key, BOLD, color::ACCENT);
    f.text(x + 8, y + 76, "y / enter: accept     n / esc: reject", SMALL, color::FG);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Notification, Player, Sms, Transfer};

    fn sms(thread: i64, uid: i64, mins_ago: i64, body: &str, outgoing: bool) -> Sms {
        Sms {
            thread,
            uid,
            date: crate::proto::packet::now_ms() - mins_ago * 60_000,
            body: body.into(),
            addresses: vec![if thread == 1 { "Alex Rivera".into() } else { "+1 555 0134".into() }],
            outgoing,
            read: thread != 1,
        }
    }

    fn demo_core() -> Arc<Core> {
        let dir = std::env::temp_dir().join(format!("cc-ui-{}", uuid::Uuid::new_v4().simple()));
        let core = Core::new(crate::config::Store::open(&dir).unwrap()).unwrap();
        let mut st = core.state.lock().unwrap();
        let mut d = Device::new(&"p".repeat(32), "Pixel 8", "phone");
        d.connected = true;
        d.pair = PairState::Paired;
        d.battery = Some((76, true));
        d.notifications = vec![
            Notification { id: "1".into(), app: "Signal".into(), title: "Alex Rivera".into(), text: "Are we still on for lunch tomorrow? I can book the place near the station.".into(), time: crate::proto::packet::now_ms() - 120_000, dismissable: true, reply_id: Some("r1".into()), actions: vec!["Mark read".into(), "Mute".into()] },
            Notification { id: "2".into(), app: "Gmail".into(), title: "Your order has shipped".into(), text: "Tracking number 1Z999AA10123456784".into(), time: crate::proto::packet::now_ms() - 3_600_000, dismissable: true, reply_id: None, actions: vec![] },
            Notification { id: "3".into(), app: "Calendar".into(), title: "Standup in 10 minutes".into(), text: "Room 2B".into(), time: crate::proto::packet::now_ms() - 86_400_000 * 2, dismissable: true, reply_id: None, actions: vec![] },
        ];
        d.conversations = vec![sms(1, 3, 2, "Are we still on for lunch tomorrow?", false), sms(2, 9, 300, "Your code is 482913", false)];
        d.thread = Some((1, vec![sms(1, 1, 30, "Hey! Lunch this week?", false), sms(1, 2, 25, "Sure, Thursday works for me", true), sms(1, 3, 2, "Are we still on for lunch tomorrow?", false)]));
        d.players.insert("Spotify".into(), Player { name: "Spotify".into(), title: "Windowlicker".into(), artist: "Aphex Twin".into(), album: "Windowlicker EP".into(), playing: true, pos_ms: 95_000, length_ms: 367_000, volume: 60 });
        d.player = Some("Spotify".into());
        st.devices.insert(d.id.clone(), d);
        let mut tablet = Device::new(&"t".repeat(32), "Galaxy Tab", "tablet");
        tablet.connected = true;
        st.devices.insert(tablet.id.clone(), tablet);
        st.active = Some("p".repeat(32));
        st.clipboard = "https://kdeconnect.kde.org/ - copied from the phone".into();
        st.transfers = vec![
            Transfer { name: "IMG_2041.jpg".into(), incoming: true, done: 2_400_000, total: 2_400_000, finished: true, error: None },
            Transfer { name: "notes.txt".into(), incoming: false, done: 4_000, total: 9_000, finished: false, error: None },
        ];
        st.our_name = "CardputerZero".into();
        drop(st);
        core
    }

    fn save(f: &Frame, name: &str) {
        let Ok(dir) = std::env::var("CARDCONNECT_RENDER_DIR") else { return };
        let mut out = format!("P6\n{} {}\n255\n", f.w, f.h).into_bytes();
        for p in &f.px {
            let c = frame::to_rgb888(*p);
            out.extend_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8]);
        }
        std::fs::write(format!("{dir}/{name}.ppm"), out).unwrap();
    }

    /// Renders every view (smoke test; set CARDCONNECT_RENDER_DIR to get images).
    #[test]
    fn render_all_views() {
        let core = demo_core();
        let mut app = App::new(core.clone());
        let views: Vec<(&str, View, usize)> = vec![
            ("home", View::Home, 0),
            ("notifs", View::Notifs, 0),
            ("notif", View::Notif("1".into()), 0),
            ("convs", View::Convs, 0),
            ("thread", View::Thread { thread: 1, addresses: vec!["Alex Rivera".into()] }, 0),
            ("media", View::Media, 0),
            ("keyboard", View::Keyboard { echo: "hello from the cardputer".into() }, 0),
            ("clipboard", View::Clipboard, 0),
            ("files", files_view(std::env::temp_dir(), false), 1),
            ("transfers", View::Transfers, 0),
            ("devices", View::Devices, 1),
        ];
        for (name, view, sel) in views {
            app.stack.truncate(1);
            app.stack.push(Nav { view, sel });
            let mut f = Frame::new(W, H);
            app.draw(&mut f);
            save(&f, name);
        }
        // Reply box + toast + pair dialog.
        app.stack.truncate(1);
        app.stack.push(Nav { view: View::Notif("1".into()), sel: 0 });
        app.edit = Some(Edit::new(Purpose::Reply { reply_id: "r1".into() }, "Yes! See you at 12".into()));
        let mut f = Frame::new(W, H);
        app.draw(&mut f);
        super::super::draw_toast(&mut f, 4, 4, &super::super::Toast { title: "Signal: Alex Rivera".into(), body: "Great, booked for 12:00".into(), urgent: false });
        save(&f, "reply_toast");
        for (phase, name) in [(true, "ring_a"), (false, "ring_b")] {
            let mut f = Frame::new(W, H);
            super::super::draw_ring(&mut f, "Pixel 8", phase);
            save(&f, name);
        }
        core.state.lock().unwrap().devices.get_mut(&"t".repeat(32)).unwrap().pair = PairState::Incoming { since: Instant::now() };
        core.state.lock().unwrap().devices.get_mut(&"t".repeat(32)).unwrap().verification_key = "ADEE442D".into();
        let mut f = Frame::new(W, H);
        app.draw(&mut f);
        save(&f, "pair");
    }
}
