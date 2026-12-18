//! kdeconnect.battery: the peer's battery (shown in the status bar) and ours
//! (read from sysfs and reported to paired devices).

use crate::core::Core;
use crate::proto::packet::Packet;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// At or below this (and not charging) the peer is told the battery is low.
const LOW: i64 = 15;

pub fn request() -> Packet {
    Packet::new("kdeconnect.battery.request", json!({ "request": true }))
}

pub fn handle(core: &Arc<Core>, id: &str, p: &Packet) {
    let charge = p.i64("currentCharge").unwrap_or(-1);
    let charging = p.bool("isCharging");
    core.with_device(id, |d| d.battery = (charge >= 0).then_some((charge.min(100), charging)));
    if p.i64("thresholdEvent") == Some(1) {
        core.toast(core.device_name(id), format!("Battery low: {charge}%"));
    }
}

/// The peer asks for our battery (older clients do this on connect).
pub fn handle_request(core: &Arc<Core>, id: &str) {
    if let Some((charge, charging)) = core.local_battery() {
        core.send(id, report(charge, charging));
    }
}

pub fn report(charge: i64, charging: bool) -> Packet {
    let low = charge <= LOW && !charging;
    Packet::new(
        "kdeconnect.battery",
        json!({ "currentCharge": charge, "isCharging": charging, "thresholdEvent": if low { 1 } else { 0 } }),
    )
}

fn read(dir: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(name)).ok().map(|s| s.trim().to_string())
}

/// Find the system battery: the first power_supply of type Battery that isn't a
/// peripheral's (scope "Device", e.g. a wireless mouse).
pub fn find_local(root: &Path) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root).ok()?.flatten().map(|e| e.path()).collect();
    dirs.sort();
    dirs.into_iter().find(|d| {
        read(d, "type").as_deref() == Some("Battery")
            && read(d, "scope").as_deref() != Some("Device")
            && read(d, "capacity").is_some()
    })
}

/// (charge 0–100, charging). "Full" while on the charger counts as charging.
pub fn read_local(dir: &Path) -> Option<(i64, bool)> {
    let charge: i64 = read(dir, "capacity")?.parse().ok()?;
    let status = read(dir, "status").unwrap_or_default();
    Some((charge.clamp(0, 100), matches!(status.as_str(), "Charging" | "Full")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supply(root: &Path, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let d = root.join(name);
        std::fs::create_dir_all(&d).unwrap();
        for (f, v) in files {
            std::fs::write(d.join(f), format!("{v}\n")).unwrap();
        }
        d
    }

    #[test]
    fn finds_and_reads_battery() {
        let root = std::env::temp_dir().join(format!("cc-bat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        supply(&root, "AC", &[("type", "Mains"), ("online", "1")]);
        supply(&root, "hidpp_battery_0", &[("type", "Battery"), ("scope", "Device"), ("capacity", "50")]);
        let bat = supply(&root, "bq27220-0", &[("type", "Battery"), ("capacity", "81"), ("status", "Discharging")]);
        assert_eq!(find_local(&root), Some(bat.clone()));
        assert_eq!(read_local(&bat), Some((81, false)));
        std::fs::write(bat.join("status"), "Charging\n").unwrap();
        assert_eq!(read_local(&bat), Some((81, true)));
        std::fs::write(bat.join("status"), "Full\n").unwrap();
        std::fs::write(bat.join("capacity"), "104\n").unwrap();
        assert_eq!(read_local(&bat), Some((100, true)));
        std::fs::remove_file(bat.join("capacity")).unwrap();
        assert_eq!(read_local(&bat), None);
        assert_eq!(find_local(&root), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn report_packet() {
        let p = report(12, false);
        assert_eq!(p.kind, "kdeconnect.battery");
        assert_eq!(p.i64("currentCharge"), Some(12));
        assert_eq!(p.i64("thresholdEvent"), Some(1));
        assert_eq!(report(12, true).i64("thresholdEvent"), Some(0));
        assert_eq!(report(80, false).i64("thresholdEvent"), Some(0));
    }
}
