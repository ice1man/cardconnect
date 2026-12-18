//! Feature plugins. Each module handles its incoming packet types and builds
//! the outgoing ones.

pub mod battery;
pub mod clipboard;
pub mod findmyphone;
pub mod mousepad;
pub mod mpris;
pub mod notification;
pub mod ping;
pub mod share;
pub mod sms;

use crate::core::{Cmd, Core};
use crate::proto::packet::Packet;
use std::sync::Arc;
use tracing::debug;

/// A paired device just connected (or was just paired): fetch its current state.
pub fn on_connected(core: &Arc<Core>, id: &str) {
    core.send(id, battery::request());
    if let Some((charge, charging)) = core.local_battery() {
        core.send(id, battery::report(charge, charging));
    }
    notification::send_posted(core, id);
    core.send(id, notification::request_all());
    core.send(id, mpris::request_list());
    clipboard::on_connected(core, id);
}

pub fn handle(core: &Arc<Core>, id: &str, p: &Packet) {
    match p.kind.as_str() {
        "kdeconnect.ping" => ping::handle(core, id, p),
        "kdeconnect.battery" => battery::handle(core, id, p),
        "kdeconnect.battery.request" => battery::handle_request(core, id),
        "kdeconnect.notification" => notification::handle(core, id, p),
        "kdeconnect.notification.request" => notification::handle_request(core, id, p),
        "kdeconnect.clipboard" | "kdeconnect.clipboard.connect" => clipboard::handle(core, id, p),
        "kdeconnect.share.request" => share::handle(core, id, p),
        "kdeconnect.mpris" => mpris::handle(core, id, p),
        "kdeconnect.sms.messages" => sms::handle(core, id, p),
        "kdeconnect.findmyphone.request" => findmyphone::handle(core, id, p),
        other => debug!("unhandled packet type {other}"),
    }
}

pub fn command(core: &Arc<Core>, id: &str, cmd: Cmd) -> Result<(), String> {
    use Cmd::*;
    let sent = match cmd {
        Ping { message } => core.send(id, ping::packet(message)),
        Ring => core.send(id, findmyphone::ring()),
        SendClipboard { text } => clipboard::send(core, id, text),
        ShareText { text } => core.send(id, share::text(&text)),
        ShareUrl { url } => core.send(id, share::url(&url)),
        ShareFile { path } => return share::send_file(core, id, path),
        NotifRefresh => core.send(id, notification::request_all()),
        NotifDismiss { id: nid } => {
            core.with_device(id, |d| d.notifications.retain(|n| n.id != nid));
            core.send(id, notification::dismiss(&nid))
        }
        NotifReply { reply_id, text } => core.send(id, notification::reply(&reply_id, &text)),
        NotifAction { id: nid, action } => core.send(id, notification::action(&nid, &action)),
        MediaRefresh => core.send(id, mpris::request_list()),
        MediaSelect { player } => {
            core.with_device(id, |d| d.player = Some(player.clone()));
            core.send(id, mpris::request_now_playing(&player))
        }
        Media { action } => mpris::action(core, id, &action),
        MediaVolume { volume } => mpris::volume(core, id, volume),
        Key { key, special, ctrl, alt, shift } => {
            core.send(id, mousepad::key(key.as_deref(), special, mousepad::Mods { ctrl, alt, shift }))
        }
        SmsConversations => core.send(id, sms::request_conversations()),
        SmsThread { thread } => {
            core.with_device(id, |d| d.thread = Some((thread, vec![])));
            core.send(id, sms::request_thread(thread))
        }
        SmsSend { addresses, text } => core.send(id, sms::send(&addresses, &text)),
        SmsCloseThread => {
            core.with_device(id, |d| d.thread = None);
            true
        }
        Announce | Connect { .. } | SetActive | Pair | Unpair | AcceptPair | RejectPair => unreachable!(),
    };
    if sent {
        Ok(())
    } else {
        Err("device not connected".into())
    }
}

/// Strip control characters and cap length of text coming from the phone.
pub fn clean(s: &str, max: usize) -> String {
    s.chars().map(|c| if c == '\n' || c == '\t' { ' ' } else { c }).filter(|c| !c.is_control()).take(max).collect()
}
