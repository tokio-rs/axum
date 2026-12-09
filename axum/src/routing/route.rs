use crate::{
    body::{Body, HttpBody},
    response::Response,
    util::MapIntoResponse,
};
use axum_core::{extract::Request, response::IntoResponse};
use bytes::Bytes;
use http::{
    header::{self, CONTENT_LENGTH},
    HeaderMap, HeaderValue, Method, StatusCode,
};
use pin_project_lite::pin_project;
use std::{
    convert::Infallible,
    fmt,
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{ready, Context, Poll},
};
use tower::{
    util::{BoxCloneSyncService, MapErrLayer, Oneshot},
    ServiceExt,
};
use tower_layer::Layer;
use tower_service::Service;

/// How routes are stored inside a [`Router`](super::Router).
///
/// You normally shouldn't need to care about this type. It's used in
/// [`Router::layer`](super::Router::layer).
pub struct Route<E = Infallible>(Arc<BoxCloneSyncService<Request, Response, E>>);

impl<E> Route<E> {
    pub(crate) fn new<T>(svc: T) -> Self
    where
        T: Service<Request, Error = E> + Clone + Send + Sync + 'static,
        T::Response: IntoResponse + 'static,
        T::Future: Send + 'static,
    {
        Self(Arc::new(BoxCloneSyncService::new(MapIntoResponse::new(
            svc,
        ))))
    }

    /// Variant of [`Route::call`] that doesn't need `&mut self`.
    pub(crate) fn call_ref<B>(&self, req: Request<B>) -> RouteFuture<E>
    where
        B: HttpBody<Data = bytes::Bytes> + Send + 'static,
        B::Error: Into<axum_core::BoxError>,
    {
        self.oneshot_inner(req.map(Body::new)).not_top_level()
    }

    pub(crate) fn oneshot_inner(&self, req: Request) -> RouteFuture<E> {
        let method = req.method().clone();
        RouteFuture::new(method, BoxCloneSyncService::clone(&self.0).oneshot(req))
    }

    /// Variant of [`Route::oneshot_inner`] that takes ownership of the route. The service is only
    /// cloned if the route is shared.
    pub(crate) fn oneshot_inner_owned(self, req: Request) -> RouteFuture<E> {
        let method = req.method().clone();
        let svc = Arc::try_unwrap(self.0).unwrap_or_else(|svc| BoxCloneSyncService::clone(&svc));
        RouteFuture::new(method, svc.oneshot(req))
    }

    pub(crate) fn layer<L, NewError>(self, layer: L) -> Route<NewError>
    where
        L: Layer<Self> + Clone + Send + 'static,
        L::Service: Service<Request> + Clone + Send + Sync + 'static,
        <L::Service as Service<Request>>::Response: IntoResponse + 'static,
        <L::Service as Service<Request>>::Error: Into<NewError> + 'static,
        <L::Service as Service<Request>>::Future: Send + 'static,
        NewError: 'static,
    {
        let layer = (MapErrLayer::new(Into::into), layer);

        Route::new(layer.layer(self))
    }
}

impl<E> Clone for Route<E> {
    #[track_caller]
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<E> fmt::Debug for Route<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Route").finish()
    }
}

impl<B, E> Service<Request<B>> for Route<E>
where
    B: HttpBody<Data = bytes::Bytes> + Send + 'static,
    B::Error: Into<axum_core::BoxError>,
{
    type Response = Response;
    type Error = E;
    type Future = RouteFuture<E>;

    #[inline]
    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    #[inline]
    fn call(&mut self, req: Request<B>) -> Self::Future {
        self.call_ref(req)
    }
}

pin_project! {
    /// Response future for [`Route`].
    pub struct RouteFuture<E> {
        #[pin]
        inner: Oneshot<BoxCloneSyncService<Request, Response, E>, Request>,
        method: Method,
        allow_header: Option<Bytes>,
        top_level: bool,
    }
}

impl<E> RouteFuture<E> {
    fn new(
        method: Method,
        inner: Oneshot<BoxCloneSyncService<Request, Response, E>, Request>,
    ) -> Self {
        Self {
            inner,
            method,
            allow_header: None,
            top_level: true,
        }
    }

    pub(crate) fn allow_header(mut self, allow_header: Bytes) -> Self {
        self.allow_header = Some(allow_header);
        self
    }

    pub(crate) fn not_top_level(mut self) -> Self {
        self.top_level = false;
        self
    }
}

impl<E> Future for RouteFuture<E> {
    type Output = Result<Response, E>;

    #[inline]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.project();
        let mut res = ready!(this.inner.poll(cx))?;

        if *this.method == Method::CONNECT && res.status().is_success() {
            // From https://httpwg.org/specs/rfc9110.html#CONNECT:
            // > A server MUST NOT send any Transfer-Encoding or
            // > Content-Length header fields in a 2xx (Successful)
            // > response to CONNECT.
            if res.headers().contains_key(&CONTENT_LENGTH)
                || res.headers().contains_key(&header::TRANSFER_ENCODING)
                || res.size_hint().lower() != 0
            {
                error!("response to CONNECT with nonempty body");
                res = res.map(|_| Body::empty());
                res.headers_mut().remove(&CONTENT_LENGTH);
                res.headers_mut().remove(&header::TRANSFER_ENCODING);
            }
        } else if *this.top_level {
            if res.status() == http::StatusCode::METHOD_NOT_ALLOWED {
                // From https://httpwg.org/specs/rfc9110.html#field.allow:
                // An origin server MUST generate an `Allow` header field in a 405 (Method Not Allowed) response and MAY do so in any other response.
                set_allow_header(res.headers_mut(), this.allow_header);
            }

            // make sure to set content-length before removing the body
            set_content_length(&mut res);

            if *this.method == Method::HEAD {
                *res.body_mut() = Body::empty();
            }
        }

        Poll::Ready(Ok(res))
    }
}

fn set_allow_header(headers: &mut HeaderMap, allow_header: &mut Option<Bytes>) {
    match allow_header.take() {
        Some(allow_header) if !headers.contains_key(header::ALLOW) => {
            headers.insert(
                header::ALLOW,
                HeaderValue::from_maybe_shared(allow_header).expect("invalid `Allow` header"),
            );
        }
        _ => {}
    }
}

fn set_content_length(res: &mut Response) {
    // RFC 9110 §8.6 forbids Content-Length on 1xx and 204. On 304 it describes
    // the corresponding 200 response, so we cannot infer it from this body.
    if res.status().is_informational()
        || matches!(
            res.status(),
            StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED
        )
        || res.headers().contains_key(CONTENT_LENGTH)
    {
        return;
    }

    if let Some(size) = res.size_hint().exact() {
        let header_value = if size == 0 {
            #[allow(clippy::declare_interior_mutable_const)]
            const ZERO: HeaderValue = HeaderValue::from_static("0");

            ZERO
        } else {
            let mut buffer = itoa::Buffer::new();
            HeaderValue::from_str(buffer.format(size)).unwrap()
        };

        res.headers_mut().insert(CONTENT_LENGTH, header_value);
    }
}

pin_project! {
    /// A [`RouteFuture`] that always yields a [`Response`].
    pub struct InfallibleRouteFuture {
        #[pin]
        future: RouteFuture<Infallible>,
    }
}

impl InfallibleRouteFuture {
    pub(crate) fn new(future: RouteFuture<Infallible>) -> Self {
        Self { future }
    }
}

impl Future for InfallibleRouteFuture {
    type Output = Response;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match ready!(self.project().future.poll(cx)) {
            Ok(response) => Poll::Ready(response),
            Err(err) => match err {},
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{routing::get, test_helpers::*, Router};

    #[test]
    fn traits() {
        use crate::test_helpers::*;
        assert_send::<Route<()>>();
    }

    #[crate::test]
    async fn content_length_for_empty_responses() {
        for (status, expected_length) in [
            (StatusCode::OK, Some("0")),
            (StatusCode::NOT_MODIFIED, None),
            (StatusCode::NO_CONTENT, None),
            (StatusCode::CONTINUE, None),
        ] {
            let app = Router::new().route("/", get(move || async move { (status, Body::empty()) }));
            let res = app.oneshot(Request::new(Body::empty())).await.unwrap();

            assert_eq!(res.status(), status);
            assert_eq!(
                res.headers().get(CONTENT_LENGTH),
                expected_length.map(HeaderValue::from_static).as_ref(),
                "{status}",
            );
        }
    }

    #[crate::test]
    async fn not_modified_preserves_explicit_content_length() {
        let app = Router::new().route(
            "/",
            get(|| async {
                (
                    StatusCode::NOT_MODIFIED,
                    [(CONTENT_LENGTH, "42")],
                    Body::empty(),
                )
            }),
        );
        let res = app.oneshot(Request::new(Body::empty())).await.unwrap();

        assert_eq!(res.headers()[CONTENT_LENGTH], "42");
    }

    #[crate::test]
    async fn regression_3741() {
        const BODY: &str = "Very expensive body.";
        let content_length: HeaderValue = HeaderValue::from_str(&BODY.len().to_string()).unwrap();

        async fn handler(method: http::Method) -> Response {
            if method == http::Method::HEAD {
                ().into_response()
            } else {
                BODY.into_response()
            }
        }

        let client = TestClient::new(Router::new().route("/", get(handler)));

        let get = client.get("/").await;
        assert_eq!(get.status(), http::StatusCode::OK);
        assert_eq!(get.headers().get(CONTENT_LENGTH), Some(&content_length));

        let head = client.head("/").await;
        assert_eq!(get.status(), http::StatusCode::OK);
        assert_eq!(head.headers().get(CONTENT_LENGTH), None);
    }

    #[crate::test]
    async fn head_content_length_default() {
        const BODY: &str = "Hello world!";
        let content_length: HeaderValue = HeaderValue::from_str(&BODY.len().to_string()).unwrap();

        async fn handler() -> Response {
            BODY.into_response()
        }

        let client = TestClient::new(Router::new().route("/", get(handler)));

        let get = client.get("/").await;
        assert_eq!(get.status(), http::StatusCode::OK);
        assert_eq!(get.headers().get(CONTENT_LENGTH), Some(&content_length));

        let head = client.head("/").await;
        assert_eq!(head.status(), http::StatusCode::OK);
        assert_eq!(head.headers().get(CONTENT_LENGTH), Some(&content_length));
    }

    #[crate::test]
    async fn unit_content_length_zero() {
        let content_length: HeaderValue = HeaderValue::from_static("0");

        async fn handler() -> Response {
            ().into_response()
        }

        let client = TestClient::new(Router::new().route("/", get(handler)));

        let get = client.get("/").await;
        assert_eq!(get.status(), http::StatusCode::OK);
        assert_eq!(get.headers().get(CONTENT_LENGTH), Some(&content_length));
    }
}
