//! Remote keyboard: type on the Cardputer, keys arrive on the phone (needs the
//! KDE Connect remote keyboard enabled there).

use crate::proto::packet::Packet;
use serde_json::json;

/// Special key codes used by `kdeconnect.mousepad.request`.
pub mod special {
    pub const BACKSPACE: i64 = 1;
    pub const TAB: i64 = 2;
    pub const LEFT: i64 = 4;
    pub const UP: i64 = 5;
    pub const RIGHT: i64 = 6;
    pub const DOWN: i64 = 7;
    pub const PAGE_UP: i64 = 8;
    pub const PAGE_DOWN: i64 = 9;
    pub const HOME: i64 = 10;
    pub const END: i64 = 11;
    pub const ENTER: i64 = 12;
    pub const DELETE: i64 = 13;
    pub const ESCAPE: i64 = 14;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

pub fn key(key: Option<&str>, special: Option<i64>, m: Mods) -> Packet {
    let mut body = json!({});
    match (key, special) {
        (_, Some(s)) => body["specialKey"] = json!(s),
        (Some(k), None) => body["key"] = json!(k),
        (None, None) => {}
    }
    for (name, on) in [("ctrl", m.ctrl), ("alt", m.alt), ("shift", m.shift)] {
        if on {
            body[name] = json!(true);
        }
    }
    Packet::new("kdeconnect.mousepad.request", body)
}
