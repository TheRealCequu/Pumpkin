use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use axum::serve::Listener;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    time::{Sleep, sleep},
};

use crate::net::{PendingSlot, PendingSlots};

/// An offer and its answer take a few seconds at most, including the time to gather candidates.
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(10);

/// Accepts signaling connections up to the limits and ends each of them after a while.
pub(super) struct LimitedListener {
    listener: TcpListener,
    slots: Arc<PendingSlots>,
}

impl LimitedListener {
    pub(super) const fn new(listener: TcpListener, slots: Arc<PendingSlots>) -> Self {
        Self { listener, slots }
    }
}

impl Listener for LimitedListener {
    type Io = SignalingStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let (stream, address) = Listener::accept(&mut self.listener).await;
            if let Some(slot) = self.slots.take(address.ip(), false) {
                let stream = SignalingStream {
                    stream,
                    end: Box::pin(sleep(CONNECTION_TIMEOUT)),
                    _slot: slot,
                };
                return (stream, address);
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

/// A signaling connection that fails once its time is up, however the client behaves.
pub(super) struct SignalingStream {
    stream: TcpStream,
    end: Pin<Box<Sleep>>,
    _slot: PendingSlot,
}

impl SignalingStream {
    fn poll_end(&mut self, context: &mut Context<'_>) -> io::Result<()> {
        match self.end.as_mut().poll(context) {
            Poll::Ready(()) => Err(io::ErrorKind::TimedOut.into()),
            Poll::Pending => Ok(()),
        }
    }
}

impl AsyncRead for SignalingStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.poll_end(context)?;
        Pin::new(&mut self.stream).poll_read(context, buffer)
    }
}

impl AsyncWrite for SignalingStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.poll_end(context)?;
        Pin::new(&mut self.stream).poll_write(context, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll_end(context)?;
        Pin::new(&mut self.stream).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll_end(context)?;
        Pin::new(&mut self.stream).poll_shutdown(context)
    }
}
