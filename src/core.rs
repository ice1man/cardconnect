//! The daemon core: owns device links, pairing, and dispatches packets to plugins.

use crate::config::{Store, TrustedMeta};
use crate::identity::Identity;
use crate::plugins;
use crate::proto::discovery::Discovery;
use crate::proto::link::{self, Link};
use crate::proto::packet::{Packet, MAX_PACKET_LEN};
use crate::proto::pairing;
use crate::proto::tls::Tls;
use crate::state::{Device, PairState, State};
use crate::ui::{Toast, UiMsg};
use futures_util::StreamExt;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tokio_util::codec::{FramedRead, LinesCodec};
use tracing::{debug, info, warn};

const PAIR_TIMEOUT: Duration = Duration::from_secs(30);

/// Commands from the UI or the control socket.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Cmd {
    Announce,
    Connect { ip: IpAddr },
    SetActive,
    Pair,
    Unpair,
    AcceptPair,
    RejectPair,
    Ping { message: Option<String> },
    Ring,
    SendClipboard { text: Option<String> },
    ShareText { text: String },
    ShareUrl { url: String },
    ShareFile { path: String },
    NotifRefresh,
    NotifDismiss { id: String },
    NotifReply { reply_id: String, text: String },
    NotifAction { id: String, action: String },
    MediaRefresh,
    MediaSelect { player: String },
    Media { action: String },
    MediaVolume { volume: i64 },
    Key {
        key: Option<String>,
        special: Option<i64>,
        #[serde(default)]
        ctrl: bool,
        #[serde(default)]
        alt: bool,
        #[serde(default)]
        shift: bool,
    },
    SmsConversations,
    SmsThread { thread: i64 },
    SmsSend { addresses: Vec<String>, text: String },
    SmsCloseThread,
}

/// A command addressed to a device (`None` = the active device).
#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub device: Option<String>,
    #[serde(flatten)]
    pub cmd: Cmd,
}

struct LinkHandle {
    tx: mpsc::UnboundedSender<Packet>,
    epoch: u64,
    ip: IpAddr,
    cert: Vec<u8>,
    protocol: i64,
}

pub struct Core {
    pub store: Store,
    pub tls: Tls,
    identity: OnceLock<Identity>,
    pub state: Arc<Mutex<State>>,
    links: Mutex<HashMap<String, LinkHandle>>,
    connecting: Mutex<HashSet<String>>,
    pair_ts: Mutex<HashMap<String, i64>>,
    ui: Mutex<Option<std::sync::mpsc::Sender<UiMsg>>>,
    discovery: OnceLock<Discovery>,
    epoch: AtomicU64,
    pub clipboard_ts: AtomicU64,
    /// Our battery's sysfs directory, if we report one.
    battery_path: Option<std::path::PathBuf>,
    /// Last battery reading sent to peers.
    last_battery: Mutex<Option<(i64, bool)>>,
    /// Notifications posted by local apps (see `notify`), newest first.
    pub posted: Mutex<Vec<plugins::notification::Posted>>,
    /// "Find my device" alarm.
    pub alarm: Arc<crate::alarm::Alarm>,
}

impl Core {
    pub fn new(store: Store) -> anyhow::Result<Arc<Self>> {
        let tls = Tls::new(store.cert.clone(), store.key.clone_key())?;
        let mut state = State { our_name: store.config.device_name.clone(), ..Default::default() };
        for (id, meta) in store.trusted_devices() {
            let mut d = Device::new(&id, &meta.name, &meta.device_type);
            d.pair = PairState::Paired;
            state.devices.insert(id, d);
        }
        state.fix_active();
        let battery_path = if !store.config.battery {
            None
        } else if store.config.battery_path.is_empty() {
            plugins::battery::find_local(std::path::Path::new("/sys/class/power_supply"))
        } else {
            Some(crate::config::expand_tilde(&store.config.battery_path))
        };
        if let Some(p) = &battery_path {
            info!("battery: {}", p.display());
        }
        Ok(Arc::new(Core {
            store,
            tls,
            identity: OnceLock::new(),
            state: Arc::new(Mutex::new(state)),
            links: Mutex::new(HashMap::new()),
            connecting: Mutex::new(HashSet::new()),
            pair_ts: Mutex::new(HashMap::new()),
            ui: Mutex::new(None),
            discovery: OnceLock::new(),
            epoch: AtomicU64::new(1),
            clipboard_ts: AtomicU64::new(0),
            battery_path,
            last_battery: Mutex::new(None),
            posted: Mutex::new(Vec::new()),
            alarm: Arc::new(crate::alarm::Alarm::default()),
        }))
    }

    pub fn set_ui(&self, tx: std::sync::mpsc::Sender<UiMsg>) {
        *self.ui.lock().unwrap() = Some(tx);
    }

    pub fn identity(&self) -> &Identity {
        self.identity.get().expect("core started")
    }

    pub fn changed(&self) {
        if let Some(tx) = &*self.ui.lock().unwrap() {
            let _ = tx.send(UiMsg::Changed);
        }
    }

    pub fn toast(&self, title: impl Into<String>, body: impl Into<String>) {
        let t = Toast { title: title.into(), body: body.into(), urgent: false };
        info!("toast: {} — {}", t.title, t.body);
        if let Some(tx) = &*self.ui.lock().unwrap() {
            let _ = tx.send(UiMsg::Toast(t));
        }
    }

    /// Ring and flash the screen until a key is pressed or `ring_seconds` pass.
    /// `who`: who is looking (shown on screen).
    pub fn find_me(&self, who: String) {
        if let Some(tx) = &*self.ui.lock().unwrap() {
            let _ = tx.send(UiMsg::Ring(Some(who.clone())));
        }
        let ui = self.ui.lock().unwrap().clone();
        let c = &self.store.config;
        let wav = crate::ctl::socket_path().with_file_name("alarm.wav");
        info!("find my device: {who}");
        self.alarm.start(c.ring_seconds, &c.ring_command, wav, move || {
            if let Some(tx) = ui {
                let _ = tx.send(UiMsg::Ring(None));
            }
        });
    }

    pub fn urgent(&self, title: impl Into<String>, body: impl Into<String>) {
        let t = Toast { title: title.into(), body: body.into(), urgent: true };
        if let Some(tx) = &*self.ui.lock().unwrap() {
            let _ = tx.send(UiMsg::Toast(t));
        }
    }

    /// Mutate a device's state, then notify the UI.
    pub fn with_device<R>(&self, id: &str, f: impl FnOnce(&mut Device) -> R) -> Option<R> {
        let r = self.state.lock().unwrap().devices.get_mut(id).map(f);
        self.changed();
        r
    }

    pub fn device_name(&self, id: &str) -> String {
        self.state.lock().unwrap().devices.get(id).map(|d| d.name.clone()).unwrap_or_else(|| id.into())
    }

    pub fn link_peer(&self, id: &str) -> Option<(IpAddr, Vec<u8>)> {
        self.links.lock().unwrap().get(id).map(|l| (l.ip, l.cert.clone()))
    }

    /// Queue a packet for a device. Non-pairing packets only go to paired devices.
    pub fn send(&self, id: &str, p: Packet) -> bool {
        if p.kind != pairing::PAIR && !self.is_paired(id) {
            warn!("not sending {} to unpaired {id}", p.kind);
            return false;
        }
        debug!("-> {id}: {}", p.kind);
        self.links.lock().unwrap().get(id).is_some_and(|l| l.tx.send(p).is_ok())
    }

    /// Send a packet to every connected paired device.
    pub fn broadcast(&self, p: &Packet) {
        let ids: Vec<String> = self.links.lock().unwrap().keys().cloned().collect();
        for id in ids {
            if self.is_paired(&id) {
                self.send(&id, p.clone());
            }
        }
    }

    /// Our battery now: (charge, charging).
    pub fn local_battery(&self) -> Option<(i64, bool)> {
        plugins::battery::read_local(self.battery_path.as_deref()?)
    }

    /// Re-read our battery and tell paired devices if it changed.
    fn poll_battery(&self) {
        let Some(now) = self.local_battery() else { return };
        let mut last = self.last_battery.lock().unwrap();
        if *last != Some(now) {
            *last = Some(now);
            drop(last);
            self.broadcast(&plugins::battery::report(now.0, now.1));
        }
    }

    pub fn is_paired(&self, id: &str) -> bool {
        self.state.lock().unwrap().devices.get(id).is_some_and(|d| d.paired())
    }

    // ---------------------------------------------------------------- startup

    pub async fn run(self: Arc<Self>) -> anyhow::Result<()> {
        let (listener, port) = link::bind_listener(link::TCP_PORT_MIN, link::TCP_PORT_MAX).await?;
        let c = &self.store.config;
        let identity = Identity::ours(&c.device_id, &c.device_name, &c.device_type, port, self.battery_path.is_some());
        info!("I am {} ({}), TCP port {port}", identity.device_name, identity.device_id);
        let _ = self.identity.set(identity.clone());

        let (found_tx, mut found_rx) = mpsc::unbounded_channel::<(Identity, IpAddr)>();
        let disc = Discovery::start(identity, found_tx).await?;
        let _ = self.discovery.set(disc);

        // Peers that announced themselves over UDP: connect to them.
        let me = self.clone();
        tokio::spawn(async move {
            while let Some((peer, ip)) = found_rx.recv().await {
                me.clone().connect_to(peer, ip);
            }
        });

        // Peers connecting to us.
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, addr)) = listener.accept().await else { continue };
                let me = me.clone();
                tokio::spawn(async move {
                    match link::accept(&me.tls, me.identity(), tcp, addr).await {
                        Ok(l) => me.add_link(l),
                        Err(e) => debug!("incoming connection from {addr} failed: {e:#}"),
                    }
                });
            }
        });

        // Periodic housekeeping: pairing timeouts, and re-announcing while we have
        // paired devices but none of them is connected. Every announcement makes
        // each KDE Connect peer that hears it open a fresh connection (replacing
        // the one it has), so back off (30 s doubling to 5 min) rather than
        // announcing forever, and never announce just for unpaired peers.
        let me = self.clone();
        tokio::spawn(async move {
            me.announce().await;
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            let mut wait = 30u64;
            let mut since = 0u64;
            let mut n = 0u64;
            loop {
                tick.tick().await;
                me.expire_pairing();
                if n % 30 == 0 {
                    me.poll_battery();
                }
                n += 1;
                let (known, connected) = {
                    let st = me.state.lock().unwrap();
                    let paired = st.devices.values().filter(|d| d.paired());
                    paired.fold((false, false), |(_, c), d| (true, c || d.connected))
                };
                if !known || connected {
                    wait = 30;
                    since = 0;
                    continue;
                }
                since += 1;
                if since >= wait {
                    me.announce().await;
                    since = 0;
                    wait = (wait * 2).min(300);
                }
            }
        });
        Ok(())
    }

    pub async fn announce(&self) {
        if let Some(d) = self.discovery.get() {
            d.announce().await;
        }
    }

    fn connect_to(self: Arc<Self>, peer: Identity, ip: IpAddr) {
        let id = peer.device_id.clone();
        if self.links.lock().unwrap().contains_key(&id) || !self.connecting.lock().unwrap().insert(id.clone()) {
            return;
        }
        let Some(port) = peer.tcp_port else {
            self.connecting.lock().unwrap().remove(&id);
            return;
        };
        tokio::spawn(async move {
            let r = link::connect(&self.tls, self.identity(), &peer, SocketAddr::new(ip, port)).await;
            self.connecting.lock().unwrap().remove(&id);
            match r {
                Ok(l) => self.add_link(l),
                Err(e) => warn!("connecting to {} failed: {e:#}", peer.device_name),
            }
        });
    }

    // ---------------------------------------------------------------- links

    fn add_link(self: &Arc<Self>, link: Link) {
        let Link { identity: peer, peer_cert, peer_addr, stream } = link;
        let id = peer.device_id.clone();
        let trusted = self.store.trusted_cert(&id);
        if let Some(known) = &trusted {
            if *known != peer_cert {
                warn!("{} ({id}) presented a different certificate than when paired; refusing", peer.device_name);
                self.toast("Security warning", format!("{} changed its certificate. Unpair and pair again.", peer.device_name));
                return;
            }
            self.store.update_meta(&id, &TrustedMeta { name: peer.device_name.clone(), device_type: peer.device_type.clone() });
        }
        info!("connected to {} ({id}) at {peer_addr}, protocol {}", peer.device_name, peer.protocol_version);

        let epoch = self.epoch.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::unbounded_channel::<Packet>();
        self.links.lock().unwrap().insert(
            id.clone(),
            LinkHandle { tx, epoch, ip: peer_addr, cert: peer_cert, protocol: peer.protocol_version },
        );
        {
            let mut st = self.state.lock().unwrap();
            let d = st.devices.entry(id.clone()).or_insert_with(|| Device::new(&id, &peer.device_name, &peer.device_type));
            d.name = peer.device_name.clone();
            d.dtype = peer.device_type.clone();
            d.connected = true;
            d.capabilities = peer.incoming.clone();
            if trusted.is_some() {
                d.pair = PairState::Paired;
            } else if d.pair == PairState::Paired {
                d.pair = PairState::Unpaired;
            }
            st.fix_active();
        }
        self.changed();

        let (rd, mut wr) = tokio::io::split(stream);
        tokio::spawn(async move {
            while let Some(p) = rx.recv().await {
                if wr.write_all(&p.to_line()).await.is_err() {
                    break;
                }
            }
            let _ = wr.shutdown().await;
        });

        let me = self.clone();
        tokio::spawn(async move {
            let mut lines = FramedRead::new(rd, LinesCodec::new_with_max_length(MAX_PACKET_LEN));
            while let Some(line) = lines.next().await {
                let line = match line {
                    Ok(l) => l,
                    Err(e) => {
                        if me.links.lock().unwrap().get(&id).is_some_and(|l| l.epoch == epoch) {
                            warn!("link to {id} broke: {e}");
                        } else {
                            debug!("replaced link to {id} closed: {e}");
                        }
                        break;
                    }
                };
                if line.trim().is_empty() {
                    continue;
                }
                match Packet::parse(line.as_bytes()) {
                    Ok(p) => me.handle_packet(&id, p),
                    Err(e) => debug!("bad packet from {id}: {e}"),
                }
            }
            me.drop_link(&id, epoch);
        });

        if trusted.is_some() {
            plugins::on_connected(self, &peer.device_id);
        }
    }

    fn drop_link(&self, id: &str, epoch: u64) {
        let mut links = self.links.lock().unwrap();
        if links.get(id).is_some_and(|l| l.epoch == epoch) {
            links.remove(id);
            drop(links);
            info!("disconnected from {id}");
            let mut st = self.state.lock().unwrap();
            if let Some(d) = st.devices.get_mut(id) {
                d.connected = false;
                if !d.paired() {
                    d.pair = PairState::Unpaired;
                }
                d.players.clear();
            }
            st.devices.retain(|_, d| d.connected || d.paired());
            st.fix_active();
            drop(st);
            self.changed();
        }
    }

    fn handle_packet(self: &Arc<Self>, id: &str, p: Packet) {
        debug!("<- {id}: {}", p.kind);
        if p.kind == pairing::PAIR {
            return self.handle_pair(id, &p);
        }
        if !self.is_paired(id) {
            // The peer thinks we are paired but we are not: tell it.
            debug!("dropping {} from unpaired {id}", p.kind);
            self.send(id, pairing::reject());
            return;
        }
        plugins::handle(self, id, &p);
    }

    // ---------------------------------------------------------------- pairing

    fn set_verification_key(&self, id: &str, ts: i64) {
        let Some((proto, cert)) = self.links.lock().unwrap().get(id).map(|l| (l.protocol, l.cert.clone())) else { return };
        let key = pairing::verification_key(&self.store.cert, &cert, proto, ts);
        self.pair_ts.lock().unwrap().insert(id.into(), ts);
        self.with_device(id, |d| d.verification_key = key);
    }

    fn handle_pair(self: &Arc<Self>, id: &str, p: &Packet) {
        let name = self.device_name(id);
        let state = self.state.lock().unwrap().devices.get(id).map(|d| d.pair.clone());
        if !p.bool("pair") {
            info!("{name} unpaired / rejected");
            self.store.untrust(id);
            self.with_device(id, |d| d.pair = PairState::Unpaired);
            if matches!(state, Some(PairState::Paired | PairState::Requested { .. })) {
                self.toast("Unpaired", format!("{name} is no longer paired"));
            }
            return;
        }
        match state {
            Some(PairState::Requested { .. }) => self.complete_pair(id),
            Some(PairState::Paired) => {
                // Peer lost its trust in us but we still trust it: confirm again.
                self.send(id, pairing::accept());
            }
            Some(_) => {
                let ts = p.i64("timestamp").unwrap_or(0);
                self.set_verification_key(id, ts);
                let key = self.state.lock().unwrap().devices.get(id).map(|d| d.verification_key.clone()).unwrap_or_default();
                self.with_device(id, |d| d.pair = PairState::Incoming { since: Instant::now() });
                self.urgent(format!("Pair request: {name}"), format!("Key {key}. Open app to accept"));
            }
            None => {}
        }
    }

    fn complete_pair(self: &Arc<Self>, id: &str) {
        let Some(cert) = self.link_peer(id).map(|(_, c)| c) else { return };
        let (name, dtype) = {
            let st = self.state.lock().unwrap();
            st.devices.get(id).map(|d| (d.name.clone(), d.dtype.clone())).unwrap_or_default()
        };
        if let Err(e) = self.store.trust(id, &cert, &TrustedMeta { name: name.clone(), device_type: dtype }) {
            warn!("saving trust for {id}: {e}");
        }
        self.with_device(id, |d| d.pair = PairState::Paired);
        self.state.lock().unwrap().fix_active();
        self.toast("Paired", format!("Paired with {name}"));
        plugins::on_connected(self, id);
    }

    fn expire_pairing(&self) {
        let mut changed = false;
        for d in self.state.lock().unwrap().devices.values_mut() {
            if let PairState::Requested { since } | PairState::Incoming { since } = d.pair {
                if since.elapsed() > PAIR_TIMEOUT {
                    d.pair = PairState::Unpaired;
                    changed = true;
                }
            }
        }
        if changed {
            self.changed();
        }
    }

    // ---------------------------------------------------------------- commands

    fn resolve(&self, device: Option<String>) -> Option<String> {
        device.or_else(|| self.state.lock().unwrap().active.clone())
    }

    pub fn command(self: &Arc<Self>, req: Request) -> Result<(), String> {
        use Cmd::*;
        match req.cmd {
            Announce => {
                let me = self.clone();
                tokio::spawn(async move { me.announce().await });
                return Ok(());
            }
            Connect { ip } => {
                let me = self.clone();
                tokio::spawn(async move {
                    if let Some(d) = me.discovery.get() {
                        d.announce_to(ip).await;
                    }
                });
                return Ok(());
            }
            _ => {}
        }
        let id = self.resolve(req.device).ok_or("no device")?;
        if !self.state.lock().unwrap().devices.contains_key(&id) {
            return Err(format!("unknown device {id}"));
        }
        let ok = |sent: bool| if sent { Ok(()) } else { Err("device not connected".to_string()) };
        match req.cmd {
            Announce | Connect { .. } => unreachable!(),
            SetActive => {
                self.state.lock().unwrap().active = Some(id);
                self.changed();
                Ok(())
            }
            Pair => {
                if !self.links.lock().unwrap().contains_key(&id) {
                    return Err("device not connected".into());
                }
                let ts = pairing::now_secs();
                self.set_verification_key(&id, ts);
                self.with_device(&id, |d| d.pair = PairState::Requested { since: Instant::now() });
                ok(self.send(&id, pairing::request(ts)))
            }
            AcceptPair => {
                let incoming = self.state.lock().unwrap().devices.get(&id).is_some_and(|d| matches!(d.pair, PairState::Incoming { .. }));
                if !incoming {
                    return Err("no pending pair request".into());
                }
                self.send(&id, pairing::accept());
                self.complete_pair(&id);
                Ok(())
            }
            RejectPair | Unpair => {
                self.send(&id, pairing::reject());
                self.store.untrust(&id);
                self.with_device(&id, |d| d.pair = PairState::Unpaired);
                Ok(())
            }
            cmd => {
                if !self.is_paired(&id) {
                    return Err("device not paired".into());
                }
                plugins::command(self, &id, cmd)
            }
        }
    }
}
