//! HTTP body utilities.

mod unknown;
pub(crate) use unknown::Unknown;

use crate::{BoxError, Error};
use bytes::Bytes;
use futures_core::{Stream, TryStream};
use http_body::{Body as _, Frame};
use pin_project_lite::pin_project;
use std::any::Any;
use std::fmt;
use std::pin::Pin;
use std::task::{ready, Context, Poll};
use sync_wrapper::SyncWrapper;

type BoxBody = Pin<Box<dyn ErasedBody>>;

/// A body with its type erased and its error converted to [`Error`], which
/// can still be given back as the type it was made from.
trait ErasedBody: Send {
    fn poll_erased(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Error>>>;

    fn size_hint_erased(&self) -> http_body::SizeHint;

    fn is_end_stream_erased(&self) -> bool;

    /// Puts the body in `slot` if that is an `Option<Pin<Box<Self>>>`, and
    /// gives it back otherwise.
    fn into_slot(self: Pin<Box<Self>>, slot: &mut dyn Any) -> Option<BoxBody>;
}

impl fmt::Debug for dyn ErasedBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Body").finish_non_exhaustive()
    }
}

impl<B> ErasedBody for B
where
    B: http_body::Body<Data = Bytes> + Send + 'static,
    B::Error: Into<BoxError>,
{
    #[inline]
    fn poll_erased(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Error>>> {
        self.poll_frame(cx).map_err(Error::new)
    }

    #[inline]
    fn size_hint_erased(&self) -> http_body::SizeHint {
        self.size_hint()
    }

    #[inline]
    fn is_end_stream_erased(&self) -> bool {
        self.is_end_stream()
    }

    fn into_slot(self: Pin<Box<Self>>, slot: &mut dyn Any) -> Option<BoxBody> {
        match slot.downcast_mut::<Option<Pin<Box<Self>>>>() {
            Some(slot) => {
                *slot = Some(self);
                None
            }
            None => Some(self),
        }
    }
}

pub(crate) fn try_downcast<T, K>(k: K) -> Result<T, K>
where
    T: 'static,
    K: Send + 'static,
{
    let mut k = Some(k);
    if let Some(k) = <dyn std::any::Any>::downcast_mut::<Option<T>>(&mut k) {
        Ok(k.take().unwrap())
    } else {
        Err(k.unwrap())
    }
}

/// The body type used in axum requests and responses.
#[must_use]
#[derive(Debug)]
pub struct Body(BoxBody);

impl Body {
    /// Create a new `Body` that wraps another [`http_body::Body`].
    pub fn new<B>(body: B) -> Self
    where
        B: http_body::Body<Data = Bytes> + Send + 'static,
        B::Error: Into<BoxError>,
    {
        try_downcast(body).unwrap_or_else(|body| Self(Box::pin(body)))
    }

    /// Takes back the body this `Body` was created from, if it is of type `B`.
    ///
    /// Otherwise the `Body` is returned unchanged.
    ///
    /// This lets a server or a handler recognize a body type of its own, for
    /// instance to take a faster path than polling it for frames.
    ///
    /// Only the body given to [`Body::new`] is considered. A body that has been
    /// wrapped since, by a combinator or by middleware, is a different type
    /// and is not found. Passing a `Body` to [`Body::new`] does not wrap it.
    ///
    /// The body stays pinned, since it may have been polled already. If `B` is
    /// [`Unpin`], [`Pin::into_inner`] gives the box itself.
    ///
    /// # Example
    ///
    /// ```
    /// use axum_core::body::Body;
    /// use bytes::Bytes;
    /// use http_body_util::{BodyExt, Empty, Full};
    /// use std::pin::Pin;
    ///
    /// let body = Body::new(Full::new(Bytes::from("hello")));
    /// let body = body.downcast::<Empty<Bytes>>().unwrap_err();
    /// let full: Full<Bytes> = *Pin::into_inner(body.downcast().unwrap());
    ///
    /// let wrapped = Body::new(Body::new(full).map_frame(|frame| frame));
    /// assert!(wrapped.downcast::<Full<Bytes>>().is_err());
    /// ```
    pub fn downcast<B: 'static>(self) -> Result<Pin<Box<B>>, Self> {
        let mut slot: Option<Pin<Box<B>>> = None;
        match self.0.into_slot(&mut slot) {
            None => Ok(slot.expect("the body went into the slot")),
            Some(body) => Err(Self(body)),
        }
    }

    /// Create an empty body.
    pub fn empty() -> Self {
        Self::new(http_body_util::Empty::new())
    }

    /// Create a body of unknown size.
    ///
    /// This is useful in cases where a body is required to construct a
    /// response, but the size of the body is not known.
    ///
    /// For example, this can be used to respond to `HEAD` requests,
    /// for which the body of the corresponding `GET` request would be expensive
    /// to compute. Note that this particular case is also mentioned in
    /// [RFC 9110 (Section 9.3.2, Paragraph 2)].
    ///
    /// The most notable difference compared to an empty body as returned by
    /// [`Body::empty`] lies in the upper bound returned by [`Body::size_hint`]:
    /// The upper bound of the size of an empty body is 0 bytes, while there
    /// is no upper bound for the size of an unknown body.
    ///
    /// Other than the size hint, an unknown body behaves like an empty body,
    /// i.e., [`Body::is_end_stream`] returns `true`, and when polled via
    /// [`Body::poll_frame`], it immediately returns `Poll::Ready(None)`.
    ///
    /// [RFC 9110 (Section 9.3.2, Paragraph 2)]: https://datatracker.ietf.org/doc/html/rfc9110#section-9.3.2-2
    pub fn unknown() -> Self {
        Self::new(Unknown::new())
    }

    /// Create a new `Body` from a [`Stream`].
    ///
    /// [`Stream`]: https://docs.rs/futures-core/latest/futures_core/stream/trait.Stream.html
    pub fn from_stream<S>(stream: S) -> Self
    where
        S: TryStream + Send + 'static,
        S::Ok: Into<Bytes>,
        S::Error: Into<BoxError>,
    {
        Self::new(StreamBody {
            stream: SyncWrapper::new(stream),
        })
    }

    /// Convert the body into a [`Stream`] of data frames.
    ///
    /// Non-data frames (such as trailers) will be discarded. Use [`http_body_util::BodyStream`] if
    /// you need a [`Stream`] of all frame types.
    ///
    /// [`http_body_util::BodyStream`]: https://docs.rs/http-body-util/latest/http_body_util/struct.BodyStream.html
    pub fn into_data_stream(self) -> BodyDataStream {
        BodyDataStream { inner: self }
    }
}

impl Default for Body {
    fn default() -> Self {
        Self::empty()
    }
}

impl From<()> for Body {
    fn from(_: ()) -> Self {
        Self::empty()
    }
}

macro_rules! body_from_impl {
    ($ty:ty) => {
        impl From<$ty> for Body {
            fn from(buf: $ty) -> Self {
                Self::new(http_body_util::Full::from(buf))
            }
        }
    };
}

body_from_impl!(&'static [u8]);
body_from_impl!(std::borrow::Cow<'static, [u8]>);
body_from_impl!(Vec<u8>);

body_from_impl!(&'static str);
body_from_impl!(std::borrow::Cow<'static, str>);
body_from_impl!(String);

body_from_impl!(Bytes);

impl http_body::Body for Body {
    type Data = Bytes;
    type Error = Error;

    #[inline]
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        self.0.as_mut().poll_erased(cx)
    }

    #[inline]
    fn size_hint(&self) -> http_body::SizeHint {
        self.0.size_hint_erased()
    }

    #[inline]
    fn is_end_stream(&self) -> bool {
        self.0.is_end_stream_erased()
    }
}

/// A stream of data frames.
///
/// Created with [`Body::into_data_stream`].
#[must_use]
#[derive(Debug)]
pub struct BodyDataStream {
    inner: Body,
}

impl Stream for BodyDataStream {
    type Item = Result<Bytes, Error>;

    #[inline]
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            match ready!(Pin::new(&mut self.inner).poll_frame(cx)?) {
                Some(frame) => match frame.into_data() {
                    Ok(data) => return Poll::Ready(Some(Ok(data))),
                    Err(_frame) => {}
                },
                None => return Poll::Ready(None),
            }
        }
    }
}

impl http_body::Body for BodyDataStream {
    type Data = Bytes;
    type Error = Error;

    #[inline]
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        Pin::new(&mut self.inner).poll_frame(cx)
    }

    #[inline]
    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    #[inline]
    fn size_hint(&self) -> http_body::SizeHint {
        self.inner.size_hint()
    }
}

pin_project! {
    struct StreamBody<S> {
        #[pin]
        stream: SyncWrapper<S>,
    }
}

impl<S> http_body::Body for StreamBody<S>
where
    S: TryStream,
    S::Ok: Into<Bytes>,
    S::Error: Into<BoxError>,
{
    type Data = Bytes;
    type Error = Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let stream = self.project().stream.get_pin_mut();
        match ready!(stream.try_poll_next(cx)) {
            Some(Ok(chunk)) => Poll::Ready(Some(Ok(Frame::data(chunk.into())))),
            Some(Err(err)) => Poll::Ready(Some(Err(Error::new(err)))),
            None => Poll::Ready(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::marker::PhantomPinned;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use bytes::Bytes;
    use futures_core::Stream;
    use http_body::Frame;
    use http_body_util::{BodyExt, Empty, Full};
    use pin_project_lite::pin_project;

    use crate::body::{try_downcast, Body};

    pin_project! {
        /// Yields one frame, then an error. Checks that it is never moved
        /// once polled, which `Body` must guarantee since it is `!Unpin`.
        struct Pinned {
            address: Option<usize>,
            polls: usize,
            #[pin]
            _pinned: PhantomPinned,
        }
    }

    impl Pinned {
        fn new() -> Self {
            Self {
                address: None,
                polls: 0,
                _pinned: PhantomPinned,
            }
        }
    }

    impl http_body::Body for Pinned {
        type Data = Bytes;
        type Error = std::io::Error;

        fn poll_frame(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
            let address = std::ptr::from_ref(&*self) as usize;
            let this = self.project();
            assert_eq!(*this.address.get_or_insert(address), address);
            *this.polls += 1;
            Poll::Ready(match *this.polls {
                1 => Some(Ok(Frame::data(Bytes::from_static(b"data")))),
                2 => Some(Err(std::io::Error::other("oops"))),
                _ => None,
            })
        }
    }

    #[tokio::test]
    async fn downcast() {
        let body = Body::new(Full::new(Bytes::from("hello")));
        let mut full: Full<Bytes> = *Pin::into_inner(body.downcast().unwrap());
        let frame = full.frame().await.unwrap().unwrap();
        assert_eq!(frame.into_data().unwrap(), "hello");
    }

    #[tokio::test]
    async fn downcast_to_another_type_returns_the_body() {
        let body = Body::new(Full::new(Bytes::from("hello")));
        let body = body.downcast::<Empty<Bytes>>().unwrap_err();
        let mut body = body.downcast::<Body>().unwrap_err();
        let frame = body.frame().await.unwrap().unwrap();
        assert_eq!(frame.into_data().unwrap(), "hello");
        assert!(body.frame().await.is_none());
    }

    #[test]
    fn downcast_does_not_look_through_wrappers() {
        let body = Body::new(Full::new(Bytes::from("hello")));
        let wrapped = Body::new(body.map_frame(|frame| frame));
        assert!(wrapped.downcast::<Full<Bytes>>().is_err());
    }

    #[test]
    fn downcast_after_rewrapping_in_body() {
        let body = Body::new(Body::new(Full::new(Bytes::from("hello"))));
        assert!(body.downcast::<Full<Bytes>>().is_ok());
    }

    #[tokio::test]
    async fn downcast_of_a_polled_body_does_not_move_it() {
        let mut body = Body::new(Pinned::new());
        let frame = body.frame().await.unwrap().unwrap();
        assert_eq!(frame.into_data().unwrap(), "data");

        // Moving the `Body` does not move what it wraps, and neither does
        // taking it out.
        let body = Box::new(body);
        let mut pinned: Pin<Box<Pinned>> = body.downcast().unwrap();
        assert_eq!(pinned.polls, 1);
        assert_eq!(pinned.address, Some(std::ptr::from_ref(&*pinned) as usize));
        let error = pinned.as_mut().frame().await.unwrap().unwrap_err();
        assert_eq!(error.to_string(), "oops");
        assert!(pinned.as_mut().frame().await.is_none());
    }

    #[tokio::test]
    async fn downcast_of_a_boxed_body_gives_back_the_box() {
        type Boxed = http_body_util::combinators::UnsyncBoxBody<Bytes, crate::Error>;

        let boxed: Boxed = Full::new(Bytes::from("hello"))
            .map_err(crate::Error::new)
            .boxed_unsync();
        let body = Body::new(boxed);
        let body = body.downcast::<Full<Bytes>>().unwrap_err();
        let mut boxed = body.downcast::<Boxed>().unwrap();
        let frame = boxed.frame().await.unwrap().unwrap();
        assert_eq!(frame.into_data().unwrap(), "hello");
    }

    #[test]
    fn test_try_downcast() {
        assert_eq!(try_downcast::<i32, _>(5_u32), Err(5_u32));
        assert_eq!(try_downcast::<i32, _>(5_i32), Ok(5_i32));
    }

    #[test]
    fn data_stream_size_hints() {
        let stream = Body::empty().into_data_stream();
        assert_eq!(Stream::size_hint(&stream), (0, None));
        let body_hint = http_body::Body::size_hint(&stream);
        assert_eq!(body_hint.lower(), 0);
        assert_eq!(body_hint.upper(), Some(0));

        let stream = Body::from("hello").into_data_stream();
        assert_eq!(Stream::size_hint(&stream), (0, None));
        let body_hint = http_body::Body::size_hint(&stream);
        assert_eq!(body_hint.lower(), 5);
        assert_eq!(body_hint.upper(), Some(5));

        let stream = Body::from_stream(stream).into_data_stream();
        assert_eq!(Stream::size_hint(&stream), (0, None));
        let body_hint = http_body::Body::size_hint(&stream);
        assert_eq!(body_hint.lower(), 0);
        assert_eq!(body_hint.upper(), None);
    }
}
