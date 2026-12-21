//! Runtime-independent Unix sockets for the IPC protocol.
//!
//! A stream implements the futures I/O traits directly. Use
//! [`split`](crate::ipc::transport::split) when separate tasks need to
//! read and write the same connection.

use std::io;
use std::net::Shutdown;
use std::os::unix::net::UnixStream as StdUnixStream;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use async_io::Async;
use futures_util::io::{AsyncRead, AsyncWrite};

use super::subscription_manager::PeerCredentials;

/// An asynchronous Unix domain socket listener.
pub type UnixListener = Async<std::os::unix::net::UnixListener>;

/// An asynchronous Unix domain socket connection.
pub type UnixStream = Async<StdUnixStream>;

/// The independently owned read side of a Unix socket.
#[derive(Debug)]
pub struct OwnedReadHalf(Arc<UnixStream>);

/// The independently owned write side of a Unix socket.
///
/// Dropping or closing this half sends EOF to the peer. The read half can
/// still receive the peer's remaining data.
#[derive(Debug)]
pub struct OwnedWriteHalf(Arc<UnixStream>);

/// Split a socket into independently owned halves, one per direction.
///
/// Both halves share the same descriptor and readiness registration.
#[must_use]
pub fn split(stream: UnixStream) -> (OwnedReadHalf, OwnedWriteHalf) {
    let socket = Arc::new(stream);
    (OwnedReadHalf(socket.clone()), OwnedWriteHalf(socket))
}

impl AsyncRead for OwnedReadHalf {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0.as_ref()).poll_read(cx, buffer)
    }

    fn poll_read_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffers: &mut [io::IoSliceMut<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0.as_ref()).poll_read_vectored(cx, buffers)
    }
}

impl AsyncWrite for OwnedWriteHalf {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0.as_ref()).poll_write(cx, buffer)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffers: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0.as_ref()).poll_write_vectored(cx, buffers)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0.as_ref()).poll_flush(cx)
    }

    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(self.0.get_ref().shutdown(Shutdown::Write))
    }
}

impl Drop for OwnedWriteHalf {
    fn drop(&mut self) {
        let _ = self.0.get_ref().shutdown(Shutdown::Write);
    }
}

/// The peer's kernel credentials at the time it connected. No identity is
/// inferred from socket ownership or from the contents of a client frame.
pub(super) fn peer_credentials(stream: &UnixStream) -> io::Result<PeerCredentials> {
    let (pid, uid, gid) = peer_ids(stream.get_ref())?;
    Ok(PeerCredentials::from_raw(pid, uid, gid))
}

type PeerIds = (Option<i32>, u32, u32);

#[cfg(any(target_os = "linux", target_os = "android"))]
fn peer_ids(stream: &StdUnixStream) -> io::Result<PeerIds> {
    use nix::sys::socket::{getsockopt, sockopt};

    let cred = getsockopt(stream, sockopt::PeerCredentials)?;
    Ok((Some(cred.pid()), cred.uid(), cred.gid()))
}

#[cfg(any(target_vendor = "apple", target_os = "dragonfly"))]
fn peer_ids(stream: &StdUnixStream) -> io::Result<PeerIds> {
    let (uid, gid) = nix::unistd::getpeereid(stream)?;
    #[cfg(target_vendor = "apple")]
    let pid = nix::sys::socket::getsockopt(stream, nix::sys::socket::sockopt::LocalPeerPid).ok();
    #[cfg(target_os = "dragonfly")]
    let pid = None;
    Ok((pid, uid.as_raw(), gid.as_raw()))
}

#[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd"))]
fn peer_ids(stream: &StdUnixStream) -> io::Result<PeerIds> {
    unix_cred::get_peer_pid_ids(stream)
}

#[cfg(any(target_os = "solaris", target_os = "illumos"))]
fn peer_ids(stream: &StdUnixStream) -> io::Result<PeerIds> {
    use uds::UnixStreamExt;

    let cred = stream.initial_peer_credentials()?;
    let pid = cred.pid().and_then(|p| i32::try_from(p.get()).ok());
    let gid = cred
        .egid()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "peer group unavailable"))?;
    Ok((pid, cred.euid(), gid))
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "solaris",
    target_os = "illumos",
)))]
fn peer_ids(_: &StdUnixStream) -> io::Result<PeerIds> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::io::{AsyncReadExt, AsyncWriteExt};

    #[acton_test::prelude::acton_test]
    async fn dropping_writer_signals_eof_and_keeps_reader_alive() {
        let (socket, mut peer) = UnixStream::pair().unwrap();
        let (mut reader, mut writer) = split(socket);
        writer.write_all(b"request").await.unwrap();
        drop(writer);
        let mut request = Vec::new();
        peer.read_to_end(&mut request).await.unwrap();
        assert_eq!(request, b"request");
        peer.write_all(b"reply").await.unwrap();
        let mut reply = [0; 5];
        reader.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"reply");
    }

    #[acton_test::prelude::acton_test]
    async fn closing_writer_signals_eof_without_dropping_it() {
        let (socket, mut peer) = UnixStream::pair().unwrap();
        let (_reader, mut writer) = split(socket);
        writer.close().await.unwrap();
        assert_eq!(peer.read(&mut [0; 1]).await.unwrap(), 0);
    }

    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "solaris",
        target_os = "illumos",
    ))]
    #[acton_test::prelude::acton_test]
    async fn accepted_socket_reports_connecting_process_credentials() {
        use nix::unistd::{Gid, Uid};

        let dir = tempfile::tempdir().unwrap();
        let address = dir.path().join("peer.sock");
        let listener = UnixListener::bind(&address).unwrap();
        let _peer = UnixStream::connect(&address).await.unwrap();
        let (socket, _) = listener.accept().await.unwrap();
        let credentials = peer_credentials(&socket).unwrap();
        #[cfg(any(target_os = "linux", target_os = "android"))]
        assert_eq!(credentials.pid(), Some(std::process::id()));
        assert_eq!(credentials.uid(), Uid::effective().as_raw());
        assert_eq!(credentials.gid(), Gid::effective().as_raw());
    }
}
