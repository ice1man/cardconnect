use super::clean;
use crate::core::Core;
use crate::proto::packet::Packet;
use crate::state::Sms;
use serde_json::{json, Value};
use std::sync::Arc;

const THREAD_MAX: usize = 200;

pub fn request_conversations() -> Packet {
    Packet::empty("kdeconnect.sms.request_conversations")
}

pub fn request_thread(thread: i64) -> Packet {
    Packet::new("kdeconnect.sms.request_conversation", json!({ "threadID": thread, "numberToRequest": 50 }))
}

pub fn send(addresses: &[String], text: &str) -> Packet {
    let addrs: Vec<Value> = addresses.iter().map(|a| json!({ "address": a })).collect();
    Packet::new("kdeconnect.sms.request", json!({ "version": 2, "addresses": addrs, "messageBody": text }))
}

fn num(v: &Value, k: &str) -> Option<i64> {
    match v.get(k)? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

pub fn parse(v: &Value) -> Option<Sms> {
    Some(Sms {
        thread: num(v, "thread_id")?,
        uid: num(v, "_id").unwrap_or(0),
        date: num(v, "date").unwrap_or(0),
        body: clean(v.get("body").and_then(|b| b.as_str()).unwrap_or(""), 4000),
        addresses: v
            .get("addresses")
            .and_then(|a| a.as_array())
            .map(|a| a.iter().filter_map(|x| x.get("address")?.as_str().map(|s| clean(s, 40))).collect())
            .unwrap_or_default(),
        outgoing: num(v, "type") == Some(2),
        read: num(v, "read").unwrap_or(1) != 0,
    })
}

/// Messages arrive both as "latest message of each conversation" and as the
/// contents of one conversation; merge them into both views.
pub fn handle(core: &Arc<Core>, id: &str, p: &Packet) {
    let Some(list) = p.body.get("messages").and_then(|m| m.as_array()) else { return };
    let msgs: Vec<Sms> = list.iter().filter_map(parse).collect();
    core.with_device(id, |d| {
        for m in &msgs {
            match d.conversations.iter_mut().find(|c| c.thread == m.thread) {
                Some(c) if c.date <= m.date => *c = m.clone(),
                Some(_) => {}
                None => d.conversations.push(m.clone()),
            }
            if let Some((t, thread)) = &mut d.thread {
                if *t == m.thread && !thread.iter().any(|x| x.uid == m.uid && x.date == m.date) {
                    thread.push(m.clone());
                }
            }
        }
        d.conversations.sort_by(|a, b| b.date.cmp(&a.date));
        if let Some((_, thread)) = &mut d.thread {
            thread.sort_by_key(|m| m.date);
            let extra = thread.len().saturating_sub(THREAD_MAX);
            thread.drain(..extra);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_android_message() {
        let v = json!({"event":1,"body":"hi there","addresses":[{"address":"+15551234"}],"date":1700000000000i64,"type":1,"read":0,"thread_id":7,"_id":42,"sub_id":1});
        let m = parse(&v).unwrap();
        assert_eq!(m.thread, 7);
        assert_eq!(m.addresses, vec!["+15551234"]);
        assert!(!m.outgoing && !m.read);
        assert_eq!(send(&["1".into()], "x").body["addresses"][0]["address"], "1");
    }
}
