use std::{
    fmt,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use pin_project_lite::pin_project;
use tokio::{
    io::{self, AsyncRead, AsyncWrite},
    sync::{OwnedSemaphorePermit, Semaphore},
};
use tower_serve_core::Listener;

/// Extensions to [`Listener`].
pub trait ListenerExt: Listener + Sized {
    /// Limit the number of concurrent connections. Once the limit has
    /// been reached, no additional connections will be accepted until
    /// an existing connection is closed. Listener implementations will
    /// typically continue to queue incoming connections, up to an OS
    /// and implementation-specific listener backlog limit.
    ///
    /// Compare [`tower::limit::concurrency`], which provides ways to
    /// limit concurrent in-flight requests, but does not limit connections
    /// that are idle or in the process of sending request headers.
    ///
    /// [`tower::limit::concurrency`]: https://docs.rs/tower/latest/tower/limit/concurrency/
    fn limit_connections(self, limit: usize) -> ConnLimiter<Self> {
        ConnLimiter {
            listener: self,
            sem: Arc::new(Semaphore::new(limit)),
        }
    }

    /// Run a mutable closure on every accepted `Io`.
    ///
    /// # Example
    ///
    /// ```
    /// use axum::{Router, routing::get, serve::ListenerExt};
    /// use tracing::trace;
    ///
    /// # async {
    /// let router = Router::new().route("/", get(|| async { "Hello, World!" }));
    ///
    /// let listener = tokio::net::TcpListener::bind("0.0.0.0:3000")
    ///     .await
    ///     .unwrap()
    ///     .tap_io(|tcp_stream| {
    ///         if let Ok(addr) = tcp_stream.peer_addr() {
    ///             trace!("accepted connection from {addr}");
    ///         }
    ///     });
    /// axum::serve(listener, router).await;
    /// # };
    /// ```
    fn tap_io<F>(self, tap_fn: F) -> TapIo<Self, F>
    where
        F: FnMut(&mut Self::Io) + Send + 'static,
    {
        TapIo {
            listener: self,
            tap_fn,
        }
    }
}

impl<L: Listener> ListenerExt for L {}

/// Return type of [`ListenerExt::limit_connections`].
///
/// See that method for details.
#[derive(Debug)]
pub struct ConnLimiter<T> {
    listener: T,
    sem: Arc<Semaphore>,
}

impl<T: Listener> Listener for ConnLimiter<T> {
    type Io = ConnLimiterIo<T::Io>;
    type Addr = T::Addr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let permit = self.sem.clone().acquire_owned().await.unwrap();
        let (io, addr) = self.listener.accept().await;
        (ConnLimiterIo { io, permit }, addr)
    }

    fn local_addr(&self) -> tokio::io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

pin_project! {
    /// A connection counted by [`ConnLimiter`].
    ///
    /// See [`ListenerExt::limit_connections`] for details.
    #[derive(Debug)]
    pub struct ConnLimiterIo<T> {
        #[pin]
        io: T,
        permit: OwnedSemaphorePermit,
    }
}

// Simply forward implementation to `io` field.
impl<T: AsyncRead> AsyncRead for ConnLimiterIo<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.project().io.poll_read(cx, buf)
    }
}

// Simply forward implementation to `io` field.
impl<T: AsyncWrite> AsyncWrite for ConnLimiterIo<T> {
    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.project().io.poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.project().io.poll_shutdown(cx)
    }

    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.project().io.poll_write(cx, buf)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.project().io.poll_write_vectored(cx, bufs)
    }
}

/// Return type of [`ListenerExt::tap_io`].
///
/// See that method for details.
pub struct TapIo<L, F> {
    listener: L,
    tap_fn: F,
}

impl<L, F> fmt::Debug for TapIo<L, F>
where
    L: Listener + fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TapIo")
            .field("listener", &self.listener)
            .finish_non_exhaustive()
    }
}

impl<L, F> Listener for TapIo<L, F>
where
    L: Listener,
    F: FnMut(&mut L::Io) + Send + 'static,
{
    type Io = L::Io;
    type Addr = L::Addr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (mut io, addr) = self.listener.accept().await;
        (self.tap_fn)(&mut io);
        (io, addr)
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::{io, time};

    use super::{Listener, ListenerExt};

    #[tokio::test]
    async fn tap_io_can_unset_nodelay() {
        let mut listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .tap_io(|stream| stream.set_nodelay(false).unwrap());
        let addr = listener.local_addr().unwrap();
        let _client = tokio::net::TcpStream::connect(addr).await.unwrap();

        let (stream, _) = listener.accept().await;

        assert!(!stream.nodelay().unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn limit_connections() {
        static COUNT: AtomicUsize = AtomicUsize::new(0);

        struct MyListener;

        impl Listener for MyListener {
            type Io = io::DuplexStream;
            type Addr = ();

            async fn accept(&mut self) -> (Self::Io, Self::Addr) {
                COUNT.fetch_add(1, Ordering::SeqCst);
                (io::duplex(0).0, ()) // dummy connection
            }

            fn local_addr(&self) -> io::Result<Self::Addr> {
                Ok(())
            }
        }

        let mut listener = MyListener.limit_connections(1);

        assert_eq!(COUNT.load(Ordering::SeqCst), 0);

        // First 'accept' succeeds immediately.
        let conn1 = listener.accept().await;
        assert_eq!(COUNT.load(Ordering::SeqCst), 1);

        time::timeout(time::Duration::from_secs(1), listener.accept())
            .await
            .expect_err("Second 'accept' should time out.");
        // It never reaches MyListener::accept to be counted.
        assert_eq!(COUNT.load(Ordering::SeqCst), 1);

        // Close the first connection.
        drop(conn1);

        // Now 'accept' again succeeds immediately.
        let _conn2 = listener.accept().await;
        assert_eq!(COUNT.load(Ordering::SeqCst), 2);
    }
}
