//! "Find my device": a loud repeating alarm until someone presses a key (or it
//! times out). The sound is generated here (no sound files needed) and played
//! with whatever the system has: PipeWire (pw-play), PulseAudio (paplay) or
//! plain ALSA (aplay). While it rings the default output is turned up to full
//! and unmuted, then put back.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

const RATE: u32 = 22050;

/// One ~1.6 s cycle: two pairs of high beeps (small speakers are loudest
/// around 2–3 kHz), then a pause.
pub fn alarm_wav() -> Vec<u8> {
    let mut pcm: Vec<i16> = Vec::new();
    let tone = |pcm: &mut Vec<i16>, hz: f32, ms: u32| {
        let n = RATE * ms / 1000;
        let ramp = (RATE / 200) as f32; // 5 ms fade in/out: no clicks
        for i in 0..n {
            let t = i as f32 / RATE as f32;
            let env = (i as f32 / ramp).min((n - i) as f32 / ramp).min(1.0);
            // Overdriven sine: close to a square wave, louder but not as harsh.
            let s = ((t * hz * std::f32::consts::TAU).sin() * 1.8).clamp(-1.0, 1.0);
            pcm.push((s * env * 30000.0) as i16);
        }
    };
    let gap = |pcm: &mut Vec<i16>, ms: u32| pcm.extend(std::iter::repeat_n(0, (RATE * ms / 1000) as usize));
    for _ in 0..2 {
        tone(&mut pcm, 2400.0, 130);
        gap(&mut pcm, 50);
        tone(&mut pcm, 3000.0, 130);
        gap(&mut pcm, 90);
    }
    gap(&mut pcm, 600);

    let data_len = (pcm.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + data_len as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

fn have(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
        .unwrap_or(false)
}

/// A system service has no XDG_RUNTIME_DIR, but the user's sound server
/// lives in /run/user/<uid>: point the players at it.
fn runtime_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR") {
        return Some(d.into());
    }
    let d = PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() }));
    d.is_dir().then_some(d)
}

fn command(name: &str) -> Command {
    let mut c = Command::new(name);
    if let Some(d) = runtime_dir() {
        c.env("XDG_RUNTIME_DIR", d);
    }
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Player {
    PipeWire,
    Pulse,
    Alsa,
}

fn pick_player() -> Option<Player> {
    let pw_running = runtime_dir().is_some_and(|d| d.join("pipewire-0").exists());
    let pulse_running = runtime_dir().is_some_and(|d| d.join("pulse/native").exists());
    if pw_running && have("pw-play") {
        Some(Player::PipeWire)
    } else if pulse_running && have("paplay") {
        Some(Player::Pulse)
    } else if have("aplay") {
        Some(Player::Alsa)
    } else {
        None
    }
}

fn play(player: Player, wav: &Path) -> std::io::Result<Child> {
    match player {
        Player::PipeWire => command("pw-play").arg("--volume").arg("1.0").arg(wav).spawn(),
        Player::Pulse => command("paplay").arg(wav).spawn(),
        Player::Alsa => command("aplay").arg("-q").arg(wav).spawn(),
    }
}

/// Turns the default output up to full and unmuted; `restore` puts it back.
struct Loud {
    wpctl_volume: Option<String>,
    wpctl_muted: bool,
}

impl Loud {
    fn up() -> Loud {
        let mut l = Loud { wpctl_volume: None, wpctl_muted: false };
        if !have("wpctl") || !runtime_dir().is_some_and(|d| d.join("pipewire-0").exists()) {
            return l;
        }
        // "Volume: 0.80" or "Volume: 0.80 [MUTED]"
        if let Ok(o) = command("wpctl").args(["get-volume", "@DEFAULT_AUDIO_SINK@"]).stdout(Stdio::piped()).output() {
            let s = String::from_utf8_lossy(&o.stdout);
            l.wpctl_volume = s.split_whitespace().nth(1).map(String::from);
            l.wpctl_muted = s.contains("MUTED");
        }
        let _ = command("wpctl").args(["set-mute", "@DEFAULT_AUDIO_SINK@", "0"]).status();
        let _ = command("wpctl").args(["set-volume", "@DEFAULT_AUDIO_SINK@", "1.0"]).status();
        l
    }

    fn restore(&self) {
        if let Some(v) = &self.wpctl_volume {
            let _ = command("wpctl").args(["set-volume", "@DEFAULT_AUDIO_SINK@", v]).status();
            if self.wpctl_muted {
                let _ = command("wpctl").args(["set-mute", "@DEFAULT_AUDIO_SINK@", "1"]).status();
            }
        }
    }
}

/// The running alarm, if any.
#[derive(Default)]
pub struct Alarm {
    current: Mutex<Option<Arc<Ringing>>>,
}

struct Ringing {
    stop: AtomicBool,
    until: Mutex<Instant>,
}

impl Alarm {
    pub fn is_ringing(&self) -> bool {
        self.current.lock().unwrap().is_some()
    }

    /// Start ringing for `secs` (or extend a running alarm). `custom`: a shell
    /// command to run instead of the built-in sound. `wav_path`: where to put
    /// the generated sound. `done` runs when it stops, however it stops.
    pub fn start(
        self: &Arc<Self>,
        secs: u64,
        custom: &str,
        wav_path: PathBuf,
        done: impl FnOnce() + Send + 'static,
    ) {
        let until = Instant::now() + Duration::from_secs(secs.max(5));
        let mut cur = self.current.lock().unwrap();
        if let Some(r) = &*cur {
            *r.until.lock().unwrap() = until;
            return;
        }
        let r = Arc::new(Ringing { stop: AtomicBool::new(false), until: Mutex::new(until) });
        *cur = Some(r.clone());
        drop(cur);
        let me = self.clone();
        let custom = custom.to_string();
        std::thread::spawn(move || {
            me.ring(&r, &custom, &wav_path);
            *me.current.lock().unwrap() = None;
            done();
        });
    }

    pub fn stop(&self) {
        if let Some(r) = &*self.current.lock().unwrap() {
            r.stop.store(true, Ordering::Relaxed);
        }
    }

    fn ring(&self, r: &Ringing, custom: &str, wav_path: &Path) {
        let over = || r.stop.load(Ordering::Relaxed) || Instant::now() >= *r.until.lock().unwrap();
        // A custom command runs once; we kill it when the alarm stops.
        let custom_cmd = (!custom.is_empty()).then(|| command("sh").arg("-c").arg(custom).spawn());
        let player = if custom_cmd.is_some() { None } else { pick_player() };
        let loud = player.map(|_| Loud::up());
        if player.is_some()
            && let Err(e) = std::fs::write(wav_path, alarm_wav())
        {
            warn!("alarm: cannot write {}: {e}", wav_path.display());
        }
        match (&custom_cmd, player) {
            (Some(_), _) => info!("alarm: running ring_command"),
            (None, Some(p)) => info!("alarm: ringing with {p:?}"),
            (None, None) => warn!("alarm: no audio player found (pw-play, paplay or aplay); screen only"),
        }
        let mut child = match custom_cmd {
            Some(Ok(c)) => Some(c),
            Some(Err(e)) => {
                warn!("alarm: ring_command failed: {e}");
                None
            }
            None => None,
        };
        while !over() {
            if let Some(p) = player {
                let running = child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
                if !running {
                    child = play(p, wav_path).map_err(|e| debug!("alarm: {p:?}: {e}")).ok();
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if let Some(mut c) = child {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(l) = loud {
            l.restore();
        }
        let _ = std::fs::remove_file(wav_path);
        info!("alarm: stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_is_well_formed() {
        let w = alarm_wav();
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(&w[8..16], b"WAVEfmt ");
        let data_len = u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize;
        assert_eq!(w.len(), 44 + data_len);
        let secs = data_len as f32 / (RATE * 2) as f32;
        assert!((1.0..3.0).contains(&secs), "{secs}");
        // Loud: some samples near full scale.
        let peak = w[44..].chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs()).max().unwrap();
        assert!(peak > 25000);
    }
}
