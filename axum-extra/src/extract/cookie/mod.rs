//! Cookie parsing and cookie jar management.
//!
//! See [`CookieJar`], [`SignedCookieJar`], and [`PrivateCookieJar`] for more details.
//!
//! ## `Key::derive_from`
//!
//! The [`Key::derive_from`] method is provided by the underlying [`cookie`] crate, whose docs
//! refer to the `key-expansion` feature. In `axum-extra`, enable **`cookie-key-expansion`**
//! instead (see the [crate-level feature list](crate#feature-flags)).

use axum_core::{
    extract::FromRequestParts,
    response::{IntoResponse, IntoResponseParts, Response, ResponseParts},
};
use http::{
    header::{COOKIE, SET_COOKIE},
    request::Parts,
    HeaderMap,
};
use std::convert::Infallible;

#[cfg(feature = "cookie-private")]
mod private;
#[cfg(feature = "cookie-signed")]
mod signed;

#[cfg(feature = "cookie-private")]
pub use self::private::PrivateCookieJar;
#[cfg(feature = "cookie-signed")]
pub use self::signed::SignedCookieJar;

pub use cookie::{Cookie, Expiration, SameSite};

/// Cookie signing and encryption key.
///
/// When using [`Key::derive_from`], enable the **`cookie-key-expansion`** feature on
/// `axum-extra` (not `key-expansion` from the [`cookie`] crate).
#[cfg(any(feature = "cookie-signed", feature = "cookie-private"))]
#[doc(inline)]
pub use cookie::Key;

/// Extractor that grabs cookies from the request and manages the jar.
///
/// Note that methods like [`CookieJar::add`], [`CookieJar::remove`], etc updates the [`CookieJar`]
/// and returns it. This value _must_ be returned from the handler as part of the response for the
/// changes to be propagated.
///
/// # Example
///
/// ```rust
/// use axum::{
///     Router,
///     routing::{post, get},
///     response::{IntoResponse, Redirect},
///     http::StatusCode,
/// };
/// use axum_extra::{
///     TypedHeader,
///     headers::authorization::{Authorization, Bearer},
///     extract::cookie::{CookieJar, Cookie},
/// };
///
/// async fn create_session(
///     TypedHeader(auth): TypedHeader<Authorization<Bearer>>,
///     jar: CookieJar,
/// ) -> Result<(CookieJar, Redirect), StatusCode> {
///     if let Some(session_id) = authorize_and_create_session(auth.token()).await {
///         Ok((
///             // the updated jar must be returned for the changes
///             // to be included in the response
///             jar.add(Cookie::new("session_id", session_id)),
///             Redirect::to("/me"),
///         ))
///     } else {
///         Err(StatusCode::UNAUTHORIZED)
///     }
/// }
///
/// async fn me(jar: CookieJar) -> Result<(), StatusCode> {
///     if let Some(session_id) = jar.get("session_id") {
///         // fetch and render user...
///         # Ok(())
///     } else {
///         Err(StatusCode::UNAUTHORIZED)
///     }
/// }
///
/// async fn authorize_and_create_session(token: &str) -> Option<String> {
///     // authorize the user and create a session...
///     # todo!()
/// }
///
/// let app = Router::new()
///     .route("/sessions", post(create_session))
///     .route("/me", get(me));
/// # let app: Router = app;
/// ```
#[must_use = "`CookieJar` should be returned as part of a `Response`, otherwise it does nothing."]
#[derive(Debug, Default, Clone)]
pub struct CookieJar {
    jar: cookie::CookieJar,
}

impl<S> FromRequestParts<S> for CookieJar
where
    S: Send + Sync,
{
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self::from_headers(&parts.headers))
    }
}

fn cookies_from_request(headers: &HeaderMap) -> impl Iterator<Item = Cookie<'static>> + '_ {
    headers
        .get_all(COOKIE)
        .into_iter()
        // Split before decoding so that a single cookie that isn't visible ASCII
        // (e.g. a raw UTF-8 value set via `document.cookie`) doesn't cause every
        // other cookie in the same header to be dropped.
        .flat_map(|value| value.as_bytes().split(|&byte| byte == b';'))
        .filter_map(|cookie| std::str::from_utf8(cookie).ok())
        .filter_map(|cookie| Cookie::parse_encoded(cookie.to_owned()).ok())
}

impl CookieJar {
    /// Create a new `CookieJar` from a map of request headers.
    ///
    /// The cookies in `headers` will be added to the jar.
    ///
    /// This is intended to be used in middleware and other places where it might be difficult to
    /// run extractors. Normally you should create `CookieJar`s through [`FromRequestParts`].
    ///
    /// [`FromRequestParts`]: axum::extract::FromRequestParts
    pub fn from_headers(headers: &HeaderMap) -> Self {
        let mut jar = cookie::CookieJar::new();
        for cookie in cookies_from_request(headers) {
            // Only keep first cookie for a specific name
            if jar.get(cookie.name()).is_none() {
                jar.add_original(cookie);
            }
        }
        Self { jar }
    }

    /// Create a new empty `CookieJar`.
    ///
    /// This is intended to be used in middleware and other places where it might be difficult to
    /// run extractors. Normally you should create `CookieJar`s through [`FromRequestParts`].
    ///
    /// If you need a jar that contains the headers from a request, use
    /// [`CookieJar::from_headers`].
    ///
    /// [`FromRequestParts`]: axum::extract::FromRequestParts
    pub fn new() -> Self {
        Self::default()
    }

    /// Get a cookie from the jar.
    ///
    /// # Example
    ///
    /// ```rust
    /// use axum_extra::extract::cookie::CookieJar;
    /// use axum::response::IntoResponse;
    ///
    /// async fn handle(jar: CookieJar) {
    ///     let value: Option<String> = jar
    ///         .get("foo")
    ///         .map(|cookie| cookie.value().to_owned());
    /// }
    /// ```
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Cookie<'static>> {
        self.jar.get(name)
    }

    /// Remove a cookie from the jar.
    ///
    /// # Example
    ///
    /// ```rust
    /// use axum_extra::extract::cookie::{CookieJar, Cookie};
    /// use axum::response::IntoResponse;
    ///
    /// async fn handle(jar: CookieJar) -> CookieJar {
    ///     jar.remove(Cookie::from("foo"))
    /// }
    /// ```
    pub fn remove<C: Into<Cookie<'static>>>(mut self, cookie: C) -> Self {
        self.jar.remove(cookie);
        self
    }

    /// Add a cookie to the jar.
    ///
    /// The value will automatically be percent-encoded.
    ///
    /// # Example
    ///
    /// ```rust
    /// use axum_extra::extract::cookie::{CookieJar, Cookie};
    /// use axum::response::IntoResponse;
    ///
    /// async fn handle(jar: CookieJar) -> CookieJar {
    ///     jar.add(Cookie::new("foo", "bar"))
    /// }
    /// ```
    #[allow(clippy::should_implement_trait)]
    pub fn add<C: Into<Cookie<'static>>>(mut self, cookie: C) -> Self {
        self.jar.add(cookie);
        self
    }

    /// Get an iterator over all cookies in the jar.
    pub fn iter(&self) -> impl Iterator<Item = &'_ Cookie<'static>> {
        self.jar.iter()
    }
}

impl IntoResponseParts for CookieJar {
    type Error = Infallible;

    fn into_response_parts(self, mut res: ResponseParts) -> Result<ResponseParts, Self::Error> {
        set_cookies(&self.jar, res.headers_mut());
        Ok(res)
    }
}

impl IntoResponse for CookieJar {
    fn into_response(self) -> Response {
        (self, ()).into_response()
    }
}

fn set_cookies(jar: &cookie::CookieJar, headers: &mut HeaderMap) {
    for cookie in jar.delta() {
        if let Ok(header_value) = cookie.encoded().to_string().parse() {
            headers.append(SET_COOKIE, header_value);
        }
    }

    // we don't need to call `jar.reset_delta()` because `into_response_parts` consumes the cookie
    // jar so it cannot be called multiple times.
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, extract::FromRef, http::Request, routing::get, Router};
    use axum_extra::extract::cookie::{Cookie, CookieJar};
    use http::{header, HeaderMap, HeaderValue};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    macro_rules! cookie_test {
        ($name:ident, $jar:ty) => {
            #[tokio::test]
            async fn $name() {
                async fn set_cookie(jar: $jar) -> impl IntoResponse {
                    jar.add(Cookie::new("key", "value"))
                }

                async fn get_cookie(jar: $jar) -> impl IntoResponse {
                    jar.get("key").unwrap().value().to_owned()
                }

                async fn remove_cookie(jar: $jar) -> impl IntoResponse {
                    jar.remove(Cookie::from("key"))
                }

                let state = AppState {
                    key: Key::generate(),
                    custom_key: CustomKey(Key::generate()),
                };

                let app = Router::new()
                    .route("/set", get(set_cookie))
                    .route("/get", get(get_cookie))
                    .route("/remove", get(remove_cookie))
                    .with_state(state);

                let res = app
                    .clone()
                    .oneshot(Request::builder().uri("/set").body(Body::empty()).unwrap())
                    .await
                    .unwrap();
                let cookie_value = res.headers()["set-cookie"].to_str().unwrap();

                let res = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .uri("/get")
                            .header("cookie", cookie_value)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                let body = body_text(res).await;
                assert_eq!(body, "value");

                let res = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .uri("/remove")
                            .header("cookie", cookie_value)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert!(res.headers()["set-cookie"]
                    .to_str()
                    .unwrap()
                    .contains("key=;"));
            }
        };
    }

    #[test]
    fn non_ascii_cookie_does_not_hide_other_cookies() {
        // Browsers send cookie values set via `document.cookie` as raw UTF-8,
        // and a cookie header may carry bytes that aren't valid UTF-8 at all.
        // Neither should make the other cookies in the header disappear.
        let mut headers = HeaderMap::new();
        headers.append(
            COOKIE,
            http::HeaderValue::from_bytes("session=abc123; lang=Français".as_bytes()).unwrap(),
        );
        headers.append(
            COOKIE,
            http::HeaderValue::from_bytes(b"theme=dark; bad=\xff").unwrap(),
        );

        let jar = CookieJar::from_headers(&headers);
        assert_eq!(jar.get("session").map(Cookie::value), Some("abc123"));
        assert_eq!(jar.get("lang").map(Cookie::value), Some("Français"));
        assert_eq!(jar.get("theme").map(Cookie::value), Some("dark"));
        assert!(jar.get("bad").is_none());
    }

    cookie_test!(plaintext_cookies, CookieJar);

    #[cfg(feature = "cookie-signed")]
    cookie_test!(signed_cookies, SignedCookieJar);
    #[cfg(feature = "cookie-signed")]
    cookie_test!(signed_cookies_with_custom_key, SignedCookieJar<CustomKey>);

    #[cfg(feature = "cookie-private")]
    cookie_test!(private_cookies, PrivateCookieJar);
    #[cfg(feature = "cookie-private")]
    cookie_test!(private_cookies_with_custom_key, PrivateCookieJar<CustomKey>);

    #[derive(Clone)]
    struct AppState {
        key: Key,
        custom_key: CustomKey,
    }

    impl FromRef<AppState> for Key {
        fn from_ref(state: &AppState) -> Self {
            state.key.clone()
        }
    }

    impl FromRef<AppState> for CustomKey {
        fn from_ref(state: &AppState) -> Self {
            state.custom_key.clone()
        }
    }

    #[derive(Clone)]
    struct CustomKey(Key);

    impl From<CustomKey> for Key {
        fn from(custom: CustomKey) -> Self {
            custom.0
        }
    }

    #[cfg(feature = "cookie")]
    #[test]
    fn select_most_specific_from_cookies_with_same_name() {
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("sid=specific_path; sid=root_path"),
        );

        // Cookies with same value are returned from most specific (left) to least-specific (right).
        // We pick the most specific one.
        assert_eq!(
            CookieJar::from_headers(&h).get("sid").unwrap().value(),
            "specific_path"
        );
    }

    #[cfg(feature = "cookie-private")]
    #[test]
    fn private_select_most_specific_from_cookies_with_same_name() {
        let key = Key::generate();
        let specific = private_cookie(&key, "admin_path");
        let broader = private_cookie(&key, "root_path");
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            format!("{specific}; {broader}").parse().unwrap(),
        );

        // Cookies with same value are returned from most specific (left) to least-specific (right).
        // We pick the most specific one.
        assert_eq!(
            PrivateCookieJar::from_headers(&h, key)
                .get("sid")
                .unwrap()
                .value(),
            "admin_path"
        );
    }

    #[cfg(feature = "cookie-signed")]
    #[test]
    fn signed_select_most_specific_from_cookies_with_same_name() {
        let key = Key::generate();
        let specific = signed_cookie(&key, "admin_path");
        let broader = signed_cookie(&key, "root_path");
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            format!("{specific}; {broader}").parse().unwrap(),
        );

        // Cookies with same value are returned from most specific (left) to least-specific (right).
        // We pick the most specific one.
        assert_eq!(
            SignedCookieJar::from_headers(&h, key)
                .get("sid")
                .unwrap()
                .value(),
            "admin_path"
        );
    }

    #[cfg(feature = "cookie-signed")]
    #[tokio::test]
    async fn signed_cannot_access_invalid_cookies() {
        async fn get_cookie(jar: SignedCookieJar) -> impl IntoResponse {
            format!("{:?}", jar.get("key"))
        }

        let state = AppState {
            key: Key::generate(),
            custom_key: CustomKey(Key::generate()),
        };

        let app = Router::new()
            .route("/get", get(get_cookie))
            .with_state(state);

        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/get")
                    .header("cookie", "key=value")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = body_text(res).await;
        assert_eq!(body, "None");
    }

    #[cfg(feature = "cookie-private")]
    #[test]
    fn private_unset_invalid_cookie() {
        let old_key = Key::generate();
        let new_key = Key::generate();

        let invalid = private_cookie(&old_key, "old_session");
        let mut req_headers = HeaderMap::new();
        req_headers.insert(header::COOKIE, invalid.parse().unwrap());

        let jar = PrivateCookieJar::from_headers(&req_headers, new_key);
        assert!(jar.get("sid").is_none());
        assert_eq!(jar.iter().count(), 0);

        // logic to remove the old cookie with some path
        let jar = jar.remove(Cookie::build(("sid", "")).path("/admin"));

        let resp = jar.into_response();
        let sc = resp
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(sc.starts_with("sid=;") && sc.contains("Max-Age=0") && sc.contains("Path=/admin"));
    }

    #[cfg(feature = "cookie-signed")]
    #[test]
    fn signed_unset_invalid_cookie() {
        let old_key = Key::generate();
        let new_key = Key::generate();

        let invalid = signed_cookie(&old_key, "old_session");
        let mut req_headers = HeaderMap::new();
        req_headers.insert(header::COOKIE, invalid.parse().unwrap());

        let jar = SignedCookieJar::from_headers(&req_headers, new_key);
        assert!(jar.get("sid").is_none());
        assert_eq!(jar.iter().count(), 0);

        // logic to remove the old cookie with some path
        let jar = jar.remove(Cookie::build(("sid", "")).path("/admin"));

        let resp = jar.into_response();
        let sc = resp
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(sc.starts_with("sid=;") && sc.contains("Max-Age=0"));
    }

    #[cfg(feature = "cookie-private")]
    #[test]
    fn private_does_not_unset_invalid_cookie_if_reset() {
        let old_key = Key::generate();
        let new_key = Key::generate();

        let rotated = private_cookie(&old_key, "old_session");

        let mut req_headers = HeaderMap::new();
        req_headers.insert(header::COOKIE, rotated.parse().unwrap());

        let jar = PrivateCookieJar::from_headers(&req_headers, new_key);
        assert!(jar.get("sid").is_none());
        assert_eq!(jar.iter().count(), 0);

        // logic to remove the old cookie with some path
        let jar = jar.remove(Cookie::build(("sid", "")).path("/admin"));

        // the handler set a new cookie as the old one is invalid
        let jar = jar.add(Cookie::new("sid", "new_session"));

        let resp = jar.into_response();
        let sc = resp
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(
            sc.starts_with("sid=") && !sc.starts_with("sid=;") && !sc.contains("Max-Age=0"),
            "{}",
            &sc
        );
    }

    #[cfg(feature = "cookie-signed")]
    #[test]
    fn signed_does_not_unset_invalid_cookie_if_reset() {
        let old_key = Key::generate();
        let new_key = Key::generate();

        let rotated = signed_cookie(&old_key, "old_session");

        let mut req_headers = HeaderMap::new();
        req_headers.insert(header::COOKIE, rotated.parse().unwrap());

        let jar = SignedCookieJar::from_headers(&req_headers, new_key);
        assert!(jar.get("sid").is_none());
        assert_eq!(jar.iter().count(), 0);

        // logic to remove the old cookie with some path
        let jar = jar.remove(Cookie::build(("sid", "")).path("/admin"));

        // the handler set a new cookie as the old one is invalid
        let jar = jar.add(Cookie::new("sid", "new_session"));

        let resp = jar.into_response();
        let sc = resp
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(
            sc.starts_with("sid=") && sc.contains("new_session") && !sc.contains("Max-Age=0"),
            "{}",
            &sc
        );
    }

    #[cfg(feature = "cookie-private")]
    fn private_cookie(k: &Key, value: &str) -> String {
        PrivateCookieJar::new(k.clone())
            .add(Cookie::new("sid", value.to_owned()))
            .into_response()
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned()
    }

    #[cfg(feature = "cookie-signed")]
    fn signed_cookie(k: &Key, value: &str) -> String {
        SignedCookieJar::new(k.clone())
            .add(Cookie::new("sid", value.to_owned()))
            .into_response()
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned()
    }

    async fn body_text<B>(body: B) -> String
    where
        B: axum::body::HttpBody,
        B::Error: std::fmt::Debug,
    {
        let bytes = body.collect().await.unwrap().to_bytes();
        String::from_utf8(bytes.to_vec()).unwrap()
    }
}
