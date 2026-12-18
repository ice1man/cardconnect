use super::clean;
use crate::core::Core;
use crate::proto::packet::Packet;
use serde_json::json;
use std::sync::Arc;

pub fn request_list() -> Packet {
    Packet::new("kdeconnect.mpris.request", json!({ "requestPlayerList": true }))
}

pub fn request_now_playing(player: &str) -> Packet {
    Packet::new("kdeconnect.mpris.request", json!({ "player": player, "requestNowPlaying": true, "requestVolume": true }))
}

fn current(core: &Core, id: &str) -> Option<String> {
    core.state.lock().unwrap().devices.get(id)?.player.clone()
}

/// action: PlayPause, Play, Pause, Next, Previous, Stop.
pub fn action(core: &Arc<Core>, id: &str, action: &str) -> bool {
    let Some(player) = current(core, id) else { return false };
    core.send(id, Packet::new("kdeconnect.mpris.request", json!({ "player": player, "action": action })))
}

pub fn volume(core: &Arc<Core>, id: &str, volume: i64) -> bool {
    let Some(player) = current(core, id) else { return false };
    let v = volume.clamp(0, 100);
    core.with_device(id, |d| {
        if let Some(p) = d.players.get_mut(&player) {
            p.volume = v;
        }
    });
    core.send(id, Packet::new("kdeconnect.mpris.request", json!({ "player": player, "setVolume": v })))
}

pub fn handle(core: &Arc<Core>, id: &str, p: &Packet) {
    if let Some(list) = p.body.get("playerList").and_then(|l| l.as_array()) {
        let names: Vec<String> = list.iter().filter_map(|n| n.as_str().map(|s| clean(s, 60))).collect();
        let want = core.with_device(id, |d| {
            d.players.retain(|k, _| names.contains(k));
            for n in &names {
                d.players.entry(n.clone()).or_insert_with(|| crate::state::Player { name: n.clone(), ..Default::default() });
            }
            if d.player.as_ref().is_none_or(|c| !names.contains(c)) {
                d.player = names.first().cloned();
            }
            d.player.clone()
        });
        if let Some(Some(player)) = want {
            core.send(id, request_now_playing(&player));
        }
    }
    let Some(player) = p.str("player").map(|s| clean(s, 60)) else { return };
    let b = &p.body;
    core.with_device(id, |d| {
        let e = d.players.entry(player.clone()).or_insert_with(|| crate::state::Player { name: player.clone(), ..Default::default() });
        let s = |k: &str| b.get(k).and_then(|v| v.as_str()).map(|v| clean(v, 120));
        if let Some(v) = s("title") {
            e.title = v;
        }
        if let Some(v) = s("artist") {
            e.artist = v;
        }
        if let Some(v) = s("album") {
            e.album = v;
        }
        if b.get("isPlaying").is_some() {
            e.playing = p.bool("isPlaying");
        }
        if let Some(v) = p.i64("pos") {
            e.pos_ms = v;
        }
        if let Some(v) = p.i64("length") {
            e.length_ms = v;
        }
        if let Some(v) = p.i64("volume") {
            e.volume = v;
        }
        if d.player.is_none() {
            d.player = Some(player.clone());
        }
    });
}
