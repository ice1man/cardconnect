//! Everything the UI shows. Written by the core, read by the UI thread.

use std::collections::BTreeMap;
use std::time::Instant;

#[derive(Debug, Clone, PartialEq)]
pub enum PairState {
    Unpaired,
    /// We asked the peer; waiting for its answer.
    Requested { since: Instant },
    /// The peer asked us; the user must accept or reject.
    Incoming { since: Instant },
    Paired,
}

#[derive(Debug, Clone)]
pub struct Notification {
    pub id: String,
    pub app: String,
    pub title: String,
    pub text: String,
    pub time: i64,
    pub dismissable: bool,
    pub reply_id: Option<String>,
    pub actions: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Player {
    pub name: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub playing: bool,
    pub pos_ms: i64,
    pub length_ms: i64,
    pub volume: i64,
}

#[derive(Debug, Clone)]
pub struct Sms {
    pub thread: i64,
    pub uid: i64,
    pub date: i64,
    pub body: String,
    pub addresses: Vec<String>,
    /// true = we sent it (type 2), false = received.
    pub outgoing: bool,
    pub read: bool,
}

#[derive(Debug, Clone)]
pub struct Transfer {
    pub name: String,
    pub incoming: bool,
    pub done: u64,
    pub total: u64,
    pub finished: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub dtype: String,
    pub connected: bool,
    pub pair: PairState,
    pub verification_key: String,
    pub battery: Option<(i64, bool)>,
    pub notifications: Vec<Notification>,
    pub players: BTreeMap<String, Player>,
    pub player: Option<String>,
    /// Latest message of each conversation, newest first.
    pub conversations: Vec<Sms>,
    /// The open conversation, oldest first.
    pub thread: Option<(i64, Vec<Sms>)>,
    pub capabilities: Vec<String>,
}

impl Device {
    pub fn new(id: &str, name: &str, dtype: &str) -> Self {
        Device {
            id: id.into(),
            name: name.into(),
            dtype: dtype.into(),
            connected: false,
            pair: PairState::Unpaired,
            verification_key: String::new(),
            battery: None,
            notifications: vec![],
            players: BTreeMap::new(),
            player: None,
            conversations: vec![],
            thread: None,
            capabilities: vec![],
        }
    }

    pub fn paired(&self) -> bool {
        self.pair == PairState::Paired
    }

    pub fn current_player(&self) -> Option<&Player> {
        self.players.get(self.player.as_ref()?)
    }
}

#[derive(Debug, Default)]
pub struct State {
    pub devices: BTreeMap<String, Device>,
    /// Device the app is talking to.
    pub active: Option<String>,
    pub clipboard: String,
    pub transfers: Vec<Transfer>,
    pub our_name: String,
}

impl State {
    pub fn active_device(&self) -> Option<&Device> {
        self.devices.get(self.active.as_ref()?)
    }

    /// Choose a sensible active device: keep the current one if still usable,
    /// otherwise the first connected paired device.
    pub fn fix_active(&mut self) {
        let usable = |d: &Device| d.connected && d.paired();
        if self.active.as_ref().and_then(|a| self.devices.get(a)).is_some_and(usable) {
            return;
        }
        if let Some(d) = self.devices.values().find(|d| usable(d)) {
            self.active = Some(d.id.clone());
        } else if self.active.as_ref().is_none_or(|a| !self.devices.contains_key(a)) {
            self.active = self.devices.values().find(|d| d.paired()).map(|d| d.id.clone());
        }
    }
}
