//! Device discovery: UDP identity broadcasts on port 1716 plus mDNS
//! (`_kdeconnect._udp`), which newer KDE Connect versions prefer.

use super::packet::Packet;
use crate::identity::Identity;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

pub const UDP_PORT: u16 = 1716;
const MDNS_TYPE: &str = "_kdeconnect._udp.local.";

pub struct Discovery {
    sock: Arc<UdpSocket>,
    identity: Identity,
    _mdns: Option<mdns_sd::ServiceDaemon>,
}

pub type Found = mpsc::UnboundedSender<(Identity, IpAddr)>;

impl Discovery {
    pub async fn start(identity: Identity, found: Found) -> anyhow::Result<Self> {
        let (sock, listening) = match UdpSocket::bind(("0.0.0.0", UDP_PORT)).await {
            Ok(s) => (s, true),
            Err(e) => {
                warn!("UDP {UDP_PORT} busy ({e}); only sending broadcasts (is kdeconnectd running?)");
                (UdpSocket::bind(("0.0.0.0", 0)).await?, false)
            }
        };
        sock.set_broadcast(true)?;
        let sock = Arc::new(sock);

        if listening {
            let (sock, our_id, found) = (sock.clone(), identity.device_id.clone(), found.clone());
            tokio::spawn(async move {
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let Ok((n, from)) = sock.recv_from(&mut buf).await else { continue };
                    let line = buf[..n].trim_ascii();
                    match Packet::parse(line).and_then(|p| Identity::from_packet(&p)) {
                        Ok(id) if id.device_id != our_id => {
                            debug!("UDP identity from {} ({from})", id.device_name);
                            let _ = found.send((id, from.ip()));
                        }
                        Ok(_) => {}
                        Err(e) => debug!("bad UDP packet from {from}: {e}"),
                    }
                }
            });
        }

        let mdns = match start_mdns(&identity, listening, sock.clone()) {
            Ok(d) => Some(d),
            Err(e) => {
                warn!("mDNS unavailable: {e}");
                None
            }
        };
        Ok(Discovery { sock, identity, _mdns: mdns })
    }

    /// Broadcast our identity so peers connect to our TCP port.
    pub async fn announce(&self) {
        let line = self.identity.to_packet().to_line();
        for addr in broadcast_addrs() {
            if let Err(e) = self.sock.send_to(&line, SocketAddr::new(addr, UDP_PORT)).await {
                debug!("broadcast to {addr} failed: {e}");
            }
        }
    }

    /// Send our identity directly to one host (used for manually added IPs).
    pub async fn announce_to(&self, ip: IpAddr) {
        let line = self.identity.to_packet().to_line();
        let _ = self.sock.send_to(&line, SocketAddr::new(ip, UDP_PORT)).await;
    }
}

fn broadcast_addrs() -> Vec<IpAddr> {
    let mut v = vec![IpAddr::V4(Ipv4Addr::BROADCAST)];
    if let Ok(ifs) = if_addrs::get_if_addrs() {
        for i in ifs {
            if let if_addrs::IfAddr::V4(ref a) = i.addr {
                if let Some(b) = a.broadcast {
                    if !i.is_loopback() && !v.contains(&IpAddr::V4(b)) {
                        v.push(IpAddr::V4(b));
                    }
                }
            }
        }
    }
    v
}

fn start_mdns(identity: &Identity, advertise: bool, sock: Arc<UdpSocket>) -> anyhow::Result<mdns_sd::ServiceDaemon> {
    use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
    let daemon = ServiceDaemon::new()?;
    if advertise {
        let host = format!("{}.local.", identity.device_id);
        let props = [
            ("id", identity.device_id.as_str()),
            ("name", identity.device_name.as_str()),
            ("type", identity.device_type.as_str()),
            ("protocol", "8"),
        ];
        let info = ServiceInfo::new(MDNS_TYPE, &identity.device_id, &host, "", UDP_PORT, &props[..])?
            .enable_addr_auto();
        daemon.register(info)?;
        info!("advertising over mDNS");
    }
    let rx = daemon.browse(MDNS_TYPE)?;
    let (our_id, line) = (identity.device_id.clone(), identity.to_packet().to_line());
    tokio::spawn(async move {
        while let Ok(ev) = rx.recv_async().await {
            if let ServiceEvent::ServiceResolved(svc) = ev {
                let id = svc.get_property_val_str("id").unwrap_or_default();
                if id == our_id {
                    continue;
                }
                // Answer by sending our identity over UDP; the peer then connects to us.
                for ip in svc.get_addresses_v4() {
                    debug!("mDNS found {id} at {ip}");
                    let _ = sock.send_to(&line, SocketAddr::new(IpAddr::V4(ip), UDP_PORT)).await;
                }
            }
        }
    });
    Ok(daemon)
}
