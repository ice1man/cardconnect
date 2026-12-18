//! Payload (file) transfers. The sender listens on a port in 1739–1764 and
//! announces it in `payloadTransferInfo`; the receiver connects and becomes
//! the TLS client. Both sides check the certificate against the device's.

use super::tls::Tls;
use anyhow::{bail, ensure, Context, Result};
use std::net::IpAddr;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub const PORT_MIN: u16 = 1739;
pub const PORT_MAX: u16 = 1764;
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(60);
const IO_TIMEOUT: Duration = Duration::from_secs(30);

fn check_cert(certs: Option<&[rustls::pki_types::CertificateDer<'_>]>, expected: &[u8]) -> Result<()> {
    let got = certs.and_then(|c| c.first()).context("no peer certificate on payload connection")?;
    ensure!(got.as_ref() == expected, "payload connection from unexpected certificate");
    Ok(())
}

/// Copy exactly `size` bytes (or until EOF when size < 0), reporting progress.
async fn copy_n<R, W>(r: &mut R, w: &mut W, size: i64, mut progress: impl FnMut(u64)) -> Result<u64>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buf = vec![0u8; 32 * 1024];
    let mut done: u64 = 0;
    loop {
        let want = if size >= 0 { (size as u64 - done).min(buf.len() as u64) as usize } else { buf.len() };
        if want == 0 {
            break;
        }
        let n = tokio::time::timeout(IO_TIMEOUT, r.read(&mut buf[..want])).await.context("payload stalled")??;
        if n == 0 {
            if size >= 0 {
                bail!("payload ended early ({done}/{size} bytes)");
            }
            break;
        }
        w.write_all(&buf[..n]).await?;
        done += n as u64;
        progress(done);
    }
    w.flush().await?;
    Ok(done)
}

/// Receive a payload announced by `port` on `ip`, writing it into `out`.
pub async fn fetch<W: AsyncWrite + Unpin>(
    tls: &Tls,
    ip: IpAddr,
    port: u16,
    size: i64,
    peer_cert: &[u8],
    out: &mut W,
    progress: impl FnMut(u64),
) -> Result<u64> {
    let tcp = tokio::time::timeout(IO_TIMEOUT, TcpStream::connect((ip, port))).await.context("connect timeout")??;
    let mut s = tls.client.connect(Tls::server_name(), tcp).await.context("payload TLS handshake")?;
    check_cert(s.get_ref().1.peer_certificates(), peer_cert)?;
    copy_n(&mut s, out, size, progress).await
}

/// A listening payload server; `port` goes into the packet's payloadTransferInfo.
pub struct Upload {
    pub port: u16,
    listener: TcpListener,
}

impl Upload {
    pub async fn bind() -> Result<Self> {
        for port in PORT_MIN..=PORT_MAX {
            if let Ok(listener) = TcpListener::bind(("0.0.0.0", port)).await {
                return Ok(Upload { port, listener });
            }
        }
        bail!("no free payload port")
    }

    /// Wait for the peer at `ip` to connect, then stream `size` bytes from `src`.
    pub async fn serve<R: AsyncRead + Unpin>(
        self,
        tls: &Tls,
        ip: IpAddr,
        peer_cert: &[u8],
        src: &mut R,
        size: i64,
        progress: impl FnMut(u64),
    ) -> Result<u64> {
        let deadline = tokio::time::Instant::now() + ACCEPT_TIMEOUT;
        let tcp = loop {
            let (tcp, addr) = tokio::time::timeout_at(deadline, self.listener.accept())
                .await
                .context("peer never fetched the payload")??;
            if addr.ip() == ip {
                break tcp;
            }
        };
        let mut s = tls.server.accept(tcp).await.context("payload TLS handshake")?;
        check_cert(s.get_ref().1.peer_certificates(), peer_cert)?;
        let n = copy_n(src, &mut s, size, progress).await?;
        let _ = s.shutdown().await;
        Ok(n)
    }
}
