//! Establishing a device link over TCP + TLS.
//!
//! The device that received the UDP identity opens the TCP connection, sends its
//! identity in plain text and then acts as the TLS *server*; the device that
//! accepted the TCP connection acts as the TLS *client*. With protocol v8 both
//! sides then exchange identity packets again inside TLS.

use super::packet::Packet;
use super::tls::{cert_common_name, Tls};
use crate::identity::Identity;
use anyhow::{bail, ensure, Context, Result};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsStream;

pub const TCP_PORT_MIN: u16 = 1716;
pub const TCP_PORT_MAX: u16 = 1764;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_IDENTITY_LEN: usize = 64 * 1024;

pub struct Link {
    pub identity: Identity,
    pub peer_cert: Vec<u8>,
    pub peer_addr: IpAddr,
    pub stream: TlsStream<TcpStream>,
}

/// Read one newline-terminated packet byte by byte, so nothing past the newline
/// (i.e. the start of the TLS handshake) is consumed.
async fn read_plain_packet<R: AsyncRead + Unpin>(r: &mut R) -> Result<Packet> {
    let mut buf: Vec<u8> = Vec::with_capacity(512);
    loop {
        let b = r.read_u8().await.context("connection closed before identity")?;
        if b == b'\n' {
            if buf.iter().all(|c| c.is_ascii_whitespace()) {
                buf.clear();
                continue;
            }
            return Packet::parse(&buf);
        }
        buf.push(b);
        ensure!(buf.len() <= MAX_IDENTITY_LEN, "identity packet too long");
    }
}

async fn read_tls_packet<R: AsyncRead + Unpin>(r: &mut R) -> Result<Packet> {
    read_plain_packet(r).await
}

/// We received a UDP identity: connect to the peer and become the TLS server.
pub async fn connect(tls: &Tls, ours: &Identity, peer: &Identity, addr: SocketAddr) -> Result<Link> {
    tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        let mut tcp = TcpStream::connect(addr).await.with_context(|| format!("connecting to {addr}"))?;
        tcp.set_nodelay(true)?;
        set_keepalive(&tcp);
        tcp.write_all(&ours.to_packet().to_line()).await?;
        let stream = tls.server.accept(tcp).await.context("TLS handshake (server)")?;
        finish(TlsStream::Server(stream), ours, peer.clone(), addr.ip()).await
    })
    .await
    .context("handshake timed out")?
}

/// A peer connected to our TCP port: read its identity and become the TLS client.
pub async fn accept(tls: &Tls, ours: &Identity, mut tcp: TcpStream, addr: SocketAddr) -> Result<Link> {
    tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        tcp.set_nodelay(true)?;
        set_keepalive(&tcp);
        let peer = Identity::from_packet(&read_plain_packet(&mut tcp).await?)?;
        ensure!(peer.device_id != ours.device_id, "connection from ourselves");
        let stream = tls.client.connect(Tls::server_name(), tcp).await.context("TLS handshake (client)")?;
        finish(TlsStream::Client(stream), ours, peer, addr.ip()).await
    })
    .await
    .context("handshake timed out")?
}

async fn finish(mut stream: TlsStream<TcpStream>, ours: &Identity, pre: Identity, ip: IpAddr) -> Result<Link> {
    let peer_cert = stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|c| c.to_vec())
        .context("peer sent no certificate")?;

    let identity = if pre.protocol_version >= 8 {
        stream.write_all(&ours.to_packet().to_line()).await?;
        stream.flush().await?;
        let id = Identity::from_packet(&read_tls_packet(&mut stream).await?)?;
        if id.device_id != pre.device_id {
            bail!("device id changed during handshake ({} -> {})", pre.device_id, id.device_id);
        }
        id
    } else {
        pre
    };

    match cert_common_name(&peer_cert) {
        Some(cn) if cn == identity.device_id => {}
        other => bail!("certificate CN {other:?} does not match device id {}", identity.device_id),
    }
    Ok(Link { identity, peer_cert, peer_addr: ip, stream })
}

fn set_keepalive(tcp: &TcpStream) {
    use std::os::fd::AsRawFd;
    let fd = tcp.as_raw_fd();
    let set = |level, name, val: libc::c_int| unsafe {
        libc::setsockopt(fd, level, name, &val as *const _ as *const libc::c_void, std::mem::size_of::<libc::c_int>() as u32);
    };
    set(libc::SOL_SOCKET, libc::SO_KEEPALIVE, 1);
    set(libc::IPPROTO_TCP, libc::TCP_KEEPIDLE, 10);
    set(libc::IPPROTO_TCP, libc::TCP_KEEPINTVL, 5);
    set(libc::IPPROTO_TCP, libc::TCP_KEEPCNT, 3);
}

/// Bind the first free TCP port in KDE Connect's range.
pub async fn bind_listener(min: u16, max: u16) -> Result<(tokio::net::TcpListener, u16)> {
    for port in min..=max {
        if let Ok(l) = tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
            return Ok((l, port));
        }
    }
    bail!("no free TCP port in {min}-{max}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::payload;
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};

    fn peer(name: &str) -> (Identity, Tls, Vec<u8>) {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let (cert_pem, key_pem) = crate::config::generate_cert(&id).unwrap();
        let cert = CertificateDer::from_pem_slice(cert_pem.as_bytes()).unwrap();
        let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).unwrap();
        let tls = Tls::new(cert.clone(), key).unwrap();
        (Identity::ours(&id, name, "laptop", 0, false), tls, cert.to_vec())
    }

    #[tokio::test]
    async fn handshake_role_swap_and_payload() {
        let (mut a_id, a_tls, a_cert) = peer("A");
        let (b_id, b_tls, b_cert) = peer("B");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        a_id.tcp_port = Some(port);

        // A "broadcast" its identity; B received it and connects (B = TLS server).
        let (a_tls2, a_id2) = (a_tls.clone(), a_id.clone());
        let server = tokio::spawn(async move {
            let (tcp, addr) = listener.accept().await.unwrap();
            accept(&a_tls2, &a_id2, tcp, addr).await
        });
        let addr: SocketAddr = ([127, 0, 0, 1], port).into();
        let mut at_b = connect(&b_tls, &b_id, &a_id, addr).await.unwrap();
        let mut at_a = server.await.unwrap().unwrap();

        assert_eq!(at_a.identity.device_id, b_id.device_id);
        assert_eq!(at_b.identity.device_id, a_id.device_id);
        assert_eq!(at_a.peer_cert, b_cert);
        assert_eq!(at_b.peer_cert, a_cert);

        // Packets flow both ways over the TLS link.
        at_a.stream.write_all(&Packet::empty("kdeconnect.ping").to_line()).await.unwrap();
        let got = read_plain_packet(&mut at_b.stream).await.unwrap();
        assert_eq!(got.kind, "kdeconnect.ping");

        // Payload: A uploads, B fetches; certificates are checked on both ends.
        let data: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        let up = payload::Upload::bind().await.unwrap();
        let pport = up.port;
        let (src, a_tls3, b_cert2) = (data.clone(), a_tls.clone(), b_cert.clone());
        let upload = tokio::spawn(async move {
            let mut r = &src[..];
            up.serve(&a_tls3, "127.0.0.1".parse().unwrap(), &b_cert2, &mut r, src.len() as i64, |_| {}).await
        });
        let mut out = vec![];
        let n = payload::fetch(&b_tls, "127.0.0.1".parse().unwrap(), pport, data.len() as i64, &a_cert, &mut out, |_| {})
            .await
            .unwrap();
        assert_eq!(n as usize, data.len());
        assert_eq!(out, data);
        upload.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn rejects_cn_mismatch() {
        // B claims A's device id in its identity but presents its own certificate.
        let (a_id, a_tls, _) = peer("A");
        let (mut b_id, b_tls, _) = peer("B");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut a_ad = a_id.clone();
        a_ad.tcp_port = Some(port);
        let liar = uuid::Uuid::new_v4().simple().to_string();
        b_id.device_id = liar;
        let server = tokio::spawn(async move {
            let (tcp, addr) = listener.accept().await.unwrap();
            accept(&a_tls, &a_id, tcp, addr).await
        });
        let _ = connect(&b_tls, &b_id, &a_ad, ([127, 0, 0, 1], port).into()).await;
        assert!(server.await.unwrap().is_err());
    }
}
