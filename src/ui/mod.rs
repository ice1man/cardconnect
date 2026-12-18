//! UI: notification toasts drawn over whatever is on the framebuffer, and the
//! full-screen app opened with the hotkey (or `cardconnect open`).

pub mod app;
pub mod fb;
pub mod frame;
pub mod input;
#[cfg(feature = "sim")]
pub mod sim;

use crate::core::Core;
use frame::{color, wrap, Frame, BOLD, H, SMALL, W};
use input::{Hotkey, KeyEvent};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct Toast {
    pub title: String,
    pub body: String,
    pub urgent: bool,
}

pub enum UiMsg {
    /// State changed; redraw if the app is open.
    Changed,
    Toast(Toast),
    Key(KeyEvent),
    /// Open or close the app.
    #[cfg_attr(not(feature = "sim"), allow(dead_code))]
    Toggle,
    /// Open the app; the sender is signalled when it closes.
    Open(Option<Sender<()>>),
    /// Close the app if it is open.
    Close,
    /// "Find my device" started (who is looking) or stopped (None).
    Ring(Option<String>),
    Quit,
}

/// A display the UI can draw on. Coordinates are logical (320×170).
pub trait Backend {
    fn blit(&mut self, f: &Frame, x: u32, y: u32);
    /// Copy what is currently on screen in a rect, to put back later.
    fn save(&mut self, x: u32, y: u32, w: u32, h: u32) -> Box<dyn std::any::Any>;
    fn restore(&mut self, saved: Box<dyn std::any::Any>);
    /// Handle window events (simulator). Returns false to quit.
    fn pump(&mut self, _tx: &Sender<UiMsg>) -> bool {
        true
    }
    fn tick(&self) -> Duration {
        Duration::from_millis(100)
    }
}

const TOAST_X: i32 = 4;
const TOAST_Y: i32 = 4;
const TOAST_W: u32 = W - 8;
const TOAST_H: u32 = 44;

/// Draw a toast card at (x, y) on `f`.
pub fn draw_toast(f: &mut Frame, x: i32, y: i32, t: &Toast) {
    let accent = if t.urgent { color::WARN } else { color::ACCENT };
    f.fill(x, y, TOAST_W, TOAST_H, color::PANEL);
    f.outline(x, y, TOAST_W, TOAST_H, accent);
    f.fill(x, y, 3, TOAST_H, accent);
    let cols = (TOAST_W as usize - 14) / 6;
    f.text_fit(x + 8, y + 3, &t.title, cols, BOLD, color::FG);
    for (i, line) in wrap(&t.body, cols).iter().take(2).enumerate() {
        let line = if i == 1 && wrap(&t.body, cols).len() > 2 { frame::ellipsize(&format!("{line} ~~"), cols) } else { line.clone() };
        f.text(x + 8, y + 17 + i as i32 * 12, &line, SMALL, color::DIM);
    }
}

/// Full-screen "find my device" alert; `phase` alternates to make it flash.
pub fn draw_ring(f: &mut Frame, who: &str, phase: bool) {
    let (bg, fg) = if phase { (color::WARN, color::BG) } else { (color::BG, color::WARN) };
    f.clear_to(bg);
    f.outline(4, 4, W - 8, H - 8, fg);
    f.outline(6, 6, W - 12, H - 12, fg);
    let big = &embedded_graphics::mono_font::iso_8859_1::FONT_10X20;
    let title = "HERE I AM!";
    f.text((W as i32 - title.len() as i32 * 10) / 2, 40, title, big, fg);
    let line = frame::ellipsize(&format!("{who} is looking for this device"), 48);
    f.text((W as i32 - line.chars().count() as i32 * 6) / 2, 82, &line, frame::FONT, fg);
    let hint = "press any key to stop";
    f.text((W as i32 - hint.len() as i32 * 6) / 2, 120, hint, BOLD, fg);
}

fn set_cursor_blink(on: bool) {
    let _ = std::fs::write("/sys/class/graphics/fbcon/cursor_blink", if on { "1" } else { "0" });
}

pub struct Ui<B: Backend> {
    core: Arc<Core>,
    backend: B,
    rx: Receiver<UiMsg>,
    tx: Sender<UiMsg>,
    grab: Option<Arc<AtomicBool>>,
    hotkey: Hotkey,
    app: app::App,
    open: bool,
    snapshot: Option<Box<dyn std::any::Any>>,
    waiters: Vec<Sender<()>>,
    queue: VecDeque<Toast>,
    current: Option<(Toast, Instant)>,
    under_toast: Option<Box<dyn std::any::Any>>,
    is_fb: bool,
    /// Find-my-device alert: who is looking, when it started, screen under it.
    ringing: Option<(String, Instant)>,
    under_ring: Option<Box<dyn std::any::Any>>,
}

impl<B: Backend> Ui<B> {
    pub fn new(core: Arc<Core>, backend: B, rx: Receiver<UiMsg>, tx: Sender<UiMsg>, grab: Option<Arc<AtomicBool>>, is_fb: bool) -> Self {
        let hotkey = Hotkey::parse(&core.store.config.hotkey).unwrap_or_else(|| {
            tracing::warn!("bad hotkey {:?}, using ctrl+alt+k", core.store.config.hotkey);
            Hotkey::parse("ctrl+alt+k").unwrap()
        });
        Ui {
            app: app::App::new(core.clone()),
            core,
            backend,
            rx,
            tx,
            grab,
            hotkey,
            open: false,
            snapshot: None,
            waiters: vec![],
            queue: VecDeque::new(),
            current: None,
            under_toast: None,
            is_fb,
            ringing: None,
            under_ring: None,
        }
    }

    fn open_app(&mut self) {
        if self.open {
            return;
        }
        // Put back what was under a toast first so the snapshot is clean.
        if let Some(s) = self.under_toast.take() {
            self.backend.restore(s);
        }
        self.snapshot = Some(self.backend.save(0, 0, W, H));
        if let Some(g) = &self.grab {
            g.store(true, Ordering::Relaxed);
        }
        if self.is_fb {
            set_cursor_blink(false);
        }
        self.app.on_open(self.current.is_some());
        self.open = true;
    }

    fn close_app(&mut self) {
        if !self.open {
            return;
        }
        self.open = false;
        if let Some(g) = &self.grab {
            g.store(false, Ordering::Relaxed);
        }
        if let Some(s) = self.snapshot.take() {
            self.backend.restore(s);
        }
        if self.is_fb {
            set_cursor_blink(true);
        }
        for w in self.waiters.drain(..) {
            let _ = w.send(());
        }
    }

    pub fn run(mut self) {
        let mut dirty = true;
        let mut last_full = Instant::now();
        let toast_time = Duration::from_secs(self.core.store.config.toast_seconds.max(1));
        loop {
            if !self.backend.pump(&self.tx) {
                return;
            }
            let mut msgs = vec![];
            match self.rx.recv_timeout(self.backend.tick()) {
                Ok(m) => msgs.push(m),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            msgs.extend(self.rx.try_iter());

            for m in msgs {
                match m {
                    UiMsg::Changed => dirty = true,
                    UiMsg::Toast(t) => {
                        if self.queue.len() < 5 {
                            self.queue.push_back(t);
                        }
                    }
                    UiMsg::Key(_) if self.ringing.is_some() => {
                        // Any key stops the alarm; the alarm thread then sends Ring(None).
                        self.core.alarm.stop();
                    }
                    UiMsg::Key(k) => {
                        if self.hotkey.matches(&k) {
                            if self.open { self.close_app() } else { self.open_app() }
                            dirty = true;
                        } else if self.open {
                            if self.app.key(k) == app::Outcome::Close {
                                self.close_app();
                            }
                            dirty = true;
                        } else if self.current.is_some() && k.key == input::Key::Esc {
                            // Esc dismisses a toast early (the key still reaches the console).
                            if let Some((_, since)) = &mut self.current {
                                *since = Instant::now() - toast_time * 3;
                            }
                        }
                    }
                    UiMsg::Toggle => {
                        if self.open { self.close_app() } else { self.open_app() }
                        dirty = true;
                    }
                    UiMsg::Open(w) => {
                        self.open_app();
                        match w {
                            Some(w) => self.waiters.push(w),
                            None => {}
                        }
                        dirty = true;
                    }
                    UiMsg::Ring(Some(who)) => {
                        if self.ringing.is_none() {
                            if let Some(s) = self.under_toast.take() {
                                self.backend.restore(s);
                            }
                            if !self.open {
                                // Take the screen and keyboard like the app does.
                                self.under_ring = Some(self.backend.save(0, 0, W, H));
                                if let Some(g) = &self.grab {
                                    g.store(true, Ordering::Relaxed);
                                }
                            }
                        }
                        self.ringing = Some((who, Instant::now()));
                    }
                    UiMsg::Ring(None) => {
                        if self.ringing.take().is_some() {
                            if let Some(s) = self.under_ring.take() {
                                self.backend.restore(s);
                            }
                            if !self.open
                                && let Some(g) = &self.grab
                            {
                                g.store(false, Ordering::Relaxed);
                            }
                            dirty = true;
                        }
                    }
                    UiMsg::Close => {
                        self.close_app();
                        dirty = true;
                    }
                    UiMsg::Quit => {
                        self.close_app();
                        if let Some(s) = self.under_toast.take() {
                            self.backend.restore(s);
                        }
                        return;
                    }
                }
            }

            if let Some((who, since)) = &self.ringing {
                let mut f = Frame::new(W, H);
                draw_ring(&mut f, who, (since.elapsed().as_millis() / 400) % 2 == 0);
                self.backend.blit(&f, 0, 0);
                continue;
            }

            // Toast lifecycle.
            if let Some((t, since)) = &self.current {
                let limit = if t.urgent { toast_time * 3 } else { toast_time };
                if since.elapsed() >= limit {
                    self.current = None;
                    if let Some(s) = self.under_toast.take() {
                        self.backend.restore(s);
                    }
                    dirty = true;
                }
            }
            if self.current.is_none() {
                if let Some(t) = self.queue.pop_front() {
                    if !self.open && self.core.store.config.overlay_toasts {
                        self.under_toast = Some(self.backend.save(TOAST_X as u32, TOAST_Y as u32, TOAST_W, TOAST_H));
                        let mut card = Frame::new(TOAST_W, TOAST_H);
                        draw_toast(&mut card, 0, 0, &t);
                        self.backend.blit(&card, TOAST_X as u32, TOAST_Y as u32);
                    }
                    self.current = Some((t, Instant::now()));
                    dirty = true;
                }
            }

            // Whatever owns the screen (e.g. the launcher) may draw over a toast:
            // repaint it each second while it is up.
            if !self.open && self.under_toast.is_some() && last_full.elapsed() >= Duration::from_secs(1) {
                if let Some((t, _)) = &self.current {
                    let mut card = Frame::new(TOAST_W, TOAST_H);
                    draw_toast(&mut card, 0, 0, t);
                    self.backend.blit(&card, TOAST_X as u32, TOAST_Y as u32);
                }
                last_full = Instant::now();
            }

            if self.open && (dirty || last_full.elapsed() >= Duration::from_secs(1)) {
                let mut f = Frame::new(W, H);
                self.app.draw(&mut f);
                if let Some((t, _)) = &self.current {
                    draw_toast(&mut f, TOAST_X, TOAST_Y, t);
                }
                self.backend.blit(&f, 0, 0);
                dirty = false;
                last_full = Instant::now();
            }
        }
    }
}
