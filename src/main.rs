mod alarm;
mod config;
mod core;
mod ctl;
mod identity;
mod notify;
mod plugins;
mod proto;
mod state;
mod ui;

use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

const USAGE: &str = "\
cardconnect — KDE Connect for the CardputerZero

Daemon:
  cardconnect [daemon]     run with the framebuffer UI (toasts + app on hotkey)
  cardconnect headless     run without any display
  cardconnect sim          run with a desktop window instead of the framebuffer
                           (build with --features sim)

Talk to the running daemon:
  cardconnect open                 open the app (returns when it is closed)
  cardconnect status               list devices (JSON)
  cardconnect pair|accept|unpair [DEVICE]
  cardconnect ping [MESSAGE]
  cardconnect ring                 make the phone ring
  cardconnect alarm [stop]         ring this device (as when a phone looks for it)
  cardconnect send FILE            send a file to the phone
  cardconnect share TEXT|URL       share text or a link
  cardconnect clip TEXT            put text on the phone's clipboard
  cardconnect toast TITLE [BODY]   show a toast on screen
  cardconnect notify [--app NAME] [--id ID] [--urgent] [--local|--remote] TITLE [BODY]
                                   post a notification: toast here and on paired devices
                                   (--local: only here, --remote: only on devices)
  cardconnect notify --cancel ID [--app NAME]
  cardconnect connect IP           ask a device at IP to connect
  cardconnect ctl JSON             send a raw command, e.g. '{\"cmd\":\"media\",\"action\":\"Next\"}'

DEVICE is a device id; it defaults to the active device.
Config: ~/.config/cardconnect/config.toml (override dir with CARDCONNECT_DIR).
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("daemon");
    let r = match mode {
        "daemon" | "headless" | "sim" => {
            init_logging();
            daemon(mode)
        }
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            Ok(())
        }
        _ => client(&args),
    };
    if let Err(e) = r {
        eprintln!("cardconnect: {e:#}");
        std::process::exit(1);
    }
}

fn init_logging() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_env("CARDCONNECT_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).with_target(false).init();
}

fn daemon(mode: &str) -> Result<()> {
    let store = config::Store::open(&config::Store::default_dir())?;
    let fb_path = store.config.framebuffer.clone();
    let kbd_path = store.config.keyboard.clone();
    let rotate = store.config.rotate;
    let core = core::Core::new(store)?;
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let _guard = rt.enter();

    let (tx, rx) = std::sync::mpsc::channel();
    let with_ui = mode != "headless";
    if with_ui {
        core.set_ui(tx.clone());
    }
    rt.block_on(async {
        ctl::serve(core.clone(), with_ui.then(|| tx.clone())).await?;
        notify::serve(core.clone()).await?;
        core.clone().run().await
    })?;

    // SIGINT/SIGTERM: close the app (restoring the screen) and exit.
    let quit = tx.clone();
    rt.spawn(async move {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = signal(SignalKind::terminate()).expect("signal handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
        let _ = quit.send(ui::UiMsg::Quit);
    });

    match mode {
        "headless" => {
            for m in rx {
                if let ui::UiMsg::Quit = m {
                    break;
                }
            }
        }
        "sim" => run_sim(core.clone(), rx, tx)?,
        _ => match ui::fb::Fb::open(&fb_path, rotate) {
            Ok(fb) => {
                let grab = Arc::new(AtomicBool::new(false));
                ui::input::spawn_evdev(kbd_path, tx.clone(), grab.clone());
                ui::Ui::new(core.clone(), fb, rx, tx, Some(grab), true).run();
            }
            Err(e) => {
                tracing::error!("no framebuffer ({e:#}); running headless");
                for m in rx {
                    if let ui::UiMsg::Quit = m {
                        break;
                    }
                }
            }
        },
    }
    let _ = std::fs::remove_file(ctl::socket_path());
    rt.shutdown_timeout(std::time::Duration::from_millis(200));
    Ok(())
}

#[cfg(feature = "sim")]
fn run_sim(core: Arc<core::Core>, rx: std::sync::mpsc::Receiver<ui::UiMsg>, tx: std::sync::mpsc::Sender<ui::UiMsg>) -> Result<()> {
    let sim = ui::sim::Sim::new()?;
    ui::Ui::new(core, sim, rx, tx, None, false).run();
    Ok(())
}

#[cfg(not(feature = "sim"))]
fn run_sim(_: Arc<core::Core>, _: std::sync::mpsc::Receiver<ui::UiMsg>, _: std::sync::mpsc::Sender<ui::UiMsg>) -> Result<()> {
    bail!("this build has no simulator; rebuild with `cargo build --features sim`")
}

/// `cardconnect notify ...`: uses the notify socket, like any other app would.
fn notify_cli(args: &[String]) -> Result<()> {
    let mut req = json!({ "op": "post", "app": "cardconnect" });
    let mut text = vec![];
    let mut it = args.iter();
    let val = |it: &mut std::slice::Iter<String>, f: &str| it.next().cloned().ok_or_else(|| anyhow::anyhow!("{f} needs a value"));
    while let Some(a) = it.next() {
        match a.as_str() {
            "--app" => req["app"] = json!(val(&mut it, a)?),
            "--id" => req["id"] = json!(val(&mut it, a)?),
            "--cancel" => {
                req["op"] = json!("cancel");
                req["id"] = json!(val(&mut it, a)?);
            }
            "--urgent" => req["urgent"] = json!(true),
            "--local" => req["forward"] = json!(false),
            "--remote" => req["toast"] = json!(false),
            "--" => text.extend(it.by_ref().cloned()),
            s if s.starts_with("--") => bail!("unknown option {s}"),
            _ => text.push(a.clone()),
        }
    }
    if req["op"] == "post" {
        if text.is_empty() {
            bail!("usage: cardconnect notify [--app NAME] [--id ID] [--urgent] [--local|--remote] TITLE [BODY]");
        }
        req["title"] = json!(text[0]);
        req["body"] = json!(text[1..].join(" "));
    }
    let reply = notify::request(&req)?;
    if reply.get("ok").and_then(|o| o.as_bool()) == Some(true) {
        if let Some(id) = reply.get("id").and_then(|i| i.as_str()) {
            println!("{id}");
        }
        Ok(())
    } else {
        bail!("{}", reply.get("error").and_then(|e| e.as_str()).unwrap_or("failed"))
    }
}

fn client(args: &[String]) -> Result<()> {
    if args[0] == "notify" {
        return notify_cli(&args[1..]);
    }
    let arg = |i: usize| args.get(i).cloned();
    let rest = || args[1..].join(" ");
    let with_dev = |cmd: &str| {
        let mut v = json!({ "cmd": cmd });
        if let Some(d) = arg(1) {
            v["device"] = json!(d);
        }
        v
    };
    let req: Value = match args[0].as_str() {
        "open" => json!({ "cmd": "open" }),
        "close" => json!({ "cmd": "close" }),
        "alarm" => match arg(1).as_deref() {
            None => json!({ "cmd": "find_me" }),
            Some("stop") => json!({ "cmd": "find_me_stop" }),
            Some(o) => bail!("usage: cardconnect alarm [stop] (got {o:?})"),
        },
        "status" => json!({ "cmd": "status" }),
        "pair" => with_dev("pair"),
        "accept" => with_dev("accept_pair"),
        "unpair" => with_dev("unpair"),
        "ping" => json!({ "cmd": "ping", "message": (args.len() > 1).then(rest) }),
        "ring" => json!({ "cmd": "ring" }),
        "send" => {
            let p = arg(1).ok_or_else(|| anyhow::anyhow!("send needs a file"))?;
            let abs = std::fs::canonicalize(&p).map_err(|e| anyhow::anyhow!("{p}: {e}"))?;
            json!({ "cmd": "share_file", "path": abs })
        }
        "share" => {
            let t = rest();
            if t.starts_with("http://") || t.starts_with("https://") {
                json!({ "cmd": "share_url", "url": t })
            } else {
                json!({ "cmd": "share_text", "text": t })
            }
        }
        "clip" => json!({ "cmd": "send_clipboard", "text": rest() }),
        "toast" => json!({ "cmd": "toast", "title": arg(1).unwrap_or_default(), "body": args.get(2..).map(|a| a.join(" ")).unwrap_or_default() }),
        "connect" => json!({ "cmd": "connect", "ip": arg(1).unwrap_or_default() }),
        "ctl" => serde_json::from_str(&rest())?,
        other => bail!("unknown command {other:?}\n\n{USAGE}"),
    };
    let reply = ctl::request(&req)?;
    if reply.get("ok").and_then(|o| o.as_bool()) == Some(true) {
        if args[0] == "status" {
            println!("{}", serde_json::to_string_pretty(&reply)?);
        }
        Ok(())
    } else {
        bail!("{}", reply.get("error").and_then(|e| e.as_str()).unwrap_or("failed"))
    }
}
