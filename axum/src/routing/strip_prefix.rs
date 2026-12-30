use crate::routing::url_params;
use http::{uri::PathAndQuery, Request, Uri};
use std::{
    sync::Arc,
    task::{Context, Poll},
};
use tower::Layer;
use tower_layer::layer_fn;
use tower_service::Service;

use super::nested::NestedRootMarker;

#[derive(Clone)]
pub(super) struct StripPrefix<S> {
    inner: S,
    prefix: Arc<str>,
    captures_count: usize,
}

impl<S> StripPrefix<S> {
    pub(super) fn layer(prefix: &str) -> impl Layer<S, Service = Self> + Clone {
        let captures_count = count_captures(prefix);
        let prefix = Arc::from(prefix);
        layer_fn(move |inner| Self {
            inner,
            prefix: Arc::clone(&prefix),
            captures_count,
        })
    }
}

impl<S, B> Service<Request<B>> for StripPrefix<S>
where
    S: Service<Request<B>>,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = S::Future;

    #[inline]
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut req: Request<B>) -> Self::Future {
        if let Some(new_uri) = strip_prefix(req.uri(), &self.prefix) {
            match new_uri {
                StrippedUri::Empty(uri) => {
                    *req.uri_mut() = uri;
                    req.extensions_mut().insert(NestedRootMarker::Root);
                }
                StrippedUri::Uri(uri) => {
                    if uri.path() == "/" {
                        req.extensions_mut().insert(NestedRootMarker::Slash);
                    }
                    *req.uri_mut() = uri;
                }
            }
        }
        url_params::advance_inner_start(req.extensions_mut(), self.captures_count);
        self.inner.call(req)
    }
}

fn count_captures(path: &str) -> usize {
    segments(path).filter_map(capture_prefix_suffix).count()
}

enum StrippedUri {
    Empty(Uri),
    Uri(Uri),
}

impl std::fmt::Display for StrippedUri {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty(_) => Ok(()),
            Self::Uri(uri) => uri.fmt(f),
        }
    }
}

fn strip_prefix(uri: &Uri, prefix: &str) -> Option<StrippedUri> {
    let path_and_query = uri.path_and_query()?;

    // Check whether the prefix matches the path and if so how long the matching prefix is.
    //
    // For example:
    //
    // prefix = /api
    // path   = /api/users
    //          ^^^^ this much is matched and the length is 4. Thus if we chop off the first 4
    //          characters we get the remainder
    //
    // prefix = /api/{version}
    // path   = /api/v0/users
    //          ^^^^^^^ this much is matched and the length is 7.
    let mut matching_prefix_length = Some(0);
    for item in zip_longest(segments(path_and_query.path()), segments(prefix)) {
        // count the `/`
        *matching_prefix_length.as_mut().unwrap() += 1;

        match item {
            Item::Both(path_segment, prefix_segment) => {
                if prefix_matches(prefix_segment, path_segment) {
                    // the prefix segment is either a param, which matches anything, or
                    // it actually matches the path segment
                    *matching_prefix_length.as_mut().unwrap() += path_segment.len();
                } else if prefix_segment.is_empty() {
                    // the prefix ended in a `/` so we got a match.
                    //
                    // For example:
                    //
                    // prefix = /foo/
                    // path   = /foo/bar
                    //
                    // The prefix matches and the new path should be `/bar`
                    break;
                } else {
                    // the prefix segment didn't match so there is no match
                    matching_prefix_length = None;
                    break;
                }
            }
            // the path had more segments than the prefix but we got a match.
            //
            // For example:
            //
            // prefix = /foo, path = /foo/bar  -> remainder `/bar`
            // prefix = /foo, path = /foo/     -> remainder `/`
            Item::First(_) => {
                *matching_prefix_length.as_mut().unwrap() -= 1;
                break;
            }
            // the prefix had more segments than the path so there is no match
            Item::Second(_) => {
                matching_prefix_length = None;
                break;
            }
        }
    }

    // if the prefix matches it will always do so up until a `/`, it cannot match only
    // part of a segment. Therefore this will always be at a char boundary and slicing won't
    // panic
    let path = uri.path();
    let prefix_length = matching_prefix_length?;
    let mut after_prefix = &path[prefix_length..];
    if !after_prefix.is_empty() && !after_prefix.starts_with('/') {
        // the prefix ended in a `/`, which the new path has to start with
        after_prefix = &path[prefix_length - 1..];
    }

    let query = path_and_query.query();
    let new_path_and_query = if after_prefix.is_empty() && query.is_none() {
        PathAndQuery::from_static("/")
    } else {
        // the new path and the query are the tail of the original, so no new string is needed
        let original = path_and_query.as_str();
        let tail_len = after_prefix.len() + query.map_or(0, |query| query.len() + 1);
        original[original.len() - tail_len..].parse().unwrap()
    };

    let mut parts = uri.clone().into_parts();
    parts.path_and_query = Some(new_path_and_query);

    let uri = Uri::from_parts(parts).unwrap();
    Some(if after_prefix.is_empty() {
        StrippedUri::Empty(uri)
    } else {
        StrippedUri::Uri(uri)
    })
}

fn segments(s: &str) -> impl Iterator<Item = &str> {
    assert!(
        s.starts_with('/'),
        "path didn't start with '/'. axum should have caught this higher up."
    );

    s.split('/')
        // skip one because paths always start with `/` so `/a/b` would become ["", "a", "b"]
        // otherwise
        .skip(1)
}

fn zip_longest<I, I2>(a: I, b: I2) -> impl Iterator<Item = Item<I::Item>>
where
    I: Iterator,
    I2: Iterator<Item = I::Item>,
{
    let a = a.map(Some).chain(std::iter::repeat_with(|| None));
    let b = b.map(Some).chain(std::iter::repeat_with(|| None));
    a.zip(b).map_while(|(a, b)| match (a, b) {
        (Some(a), Some(b)) => Some(Item::Both(a, b)),
        (Some(a), None) => Some(Item::First(a)),
        (None, Some(b)) => Some(Item::Second(b)),
        (None, None) => None,
    })
}

fn prefix_matches(prefix_segment: &str, path_segment: &str) -> bool {
    if let Some((prefix, suffix)) = capture_prefix_suffix(prefix_segment) {
        let mut path = path_segment.bytes();
        unescape_braces(prefix.bytes()).all(|byte| path.next() == Some(byte))
            && unescape_braces(suffix.bytes().rev()).all(|byte| path.next_back() == Some(byte))
    } else {
        unescape_braces(prefix_segment.bytes()).eq(path_segment.bytes())
    }
}

fn unescape_braces(mut bytes: impl Iterator<Item = u8>) -> impl Iterator<Item = u8> {
    std::iter::from_fn(move || {
        let byte = bytes.next()?;
        if matches!(byte, b'{' | b'}') {
            // Literal braces in a route pattern are escaped by doubling them.
            // Captures have already been removed from the pattern.
            bytes.next();
        }
        Some(byte)
    })
}

/// Takes a segment and returns prefix and suffix of the path, omitting the capture. Currently,
/// matchit supports only one capture so this can be a pair. If there is no capture, `None` is
/// returned.
fn capture_prefix_suffix(segment: &str) -> Option<(&str, &str)> {
    fn find_first_not_double(needle: u8, haystack: &[u8]) -> Option<usize> {
        let mut possible_capture = 0;
        while let Some(index) = haystack
            .get(possible_capture..)
            .and_then(|haystack| haystack.iter().position(|byte| byte == &needle))
        {
            let index = index + possible_capture;

            if haystack.get(index + 1) == Some(&needle) {
                possible_capture = index + 2;
                continue;
            }

            return Some(index);
        }

        None
    }

    let capture_start = find_first_not_double(b'{', segment.as_bytes())?;

    let Some(capture_end) = find_first_not_double(b'}', segment.as_bytes()) else {
        if cfg!(debug_assertions) {
            panic!(
                "Segment `{segment}` is malformed. It seems to contain a capture start but no \
                capture end. This should have been rejected at application start, please file a \
                bug in axum repository."
            );
        } else {
            // This is very bad but let's not panic in production. This will most likely not match.
            return None;
        }
    };

    if capture_start > capture_end {
        if cfg!(debug_assertions) {
            panic!(
                "Segment `{segment}` is malformed. It seems to contain a capture start after \
                capture end. This should have been rejected at application start, please file a \
                bug in axum repository."
            );
        } else {
            // This is very bad but let's not panic in production. This will most likely not match.
            return None;
        }
    }

    // Slicing may panic but we found the indexes inside the string so this should be fine.
    Some((&segment[..capture_start], &segment[capture_end + 1..]))
}

#[derive(Debug)]
enum Item<T> {
    Both(T, T),
    First(T),
    Second(T),
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::*;
    use quickcheck::Arbitrary;
    use quickcheck_macros::quickcheck;

    macro_rules! test {
        (
            $name:ident,
            uri = $uri:literal,
            prefix = $prefix:literal,
            expected = $expected:expr,
        ) => {
            #[test]
            fn $name() {
                let uri = $uri.parse().unwrap();
                let new_uri = strip_prefix(&uri, $prefix).map(|uri| uri.to_string());
                assert_eq!(new_uri.as_deref(), $expected);
            }
        };
    }

    test!(empty, uri = "/", prefix = "/", expected = Some(""),);

    test!(
        query,
        uri = "/a/b?x=1",
        prefix = "/a",
        expected = Some("/b?x=1"),
    );

    test!(
        query_prefix_is_whole_path,
        uri = "/a?x=1",
        prefix = "/a",
        expected = Some(""),
    );

    test!(
        query_trailing_slash,
        uri = "/a/?x=1",
        prefix = "/a",
        expected = Some("/?x=1"),
    );

    test!(
        query_prefix_trailing_slash,
        uri = "/a/b?x=1",
        prefix = "/a/",
        expected = Some("/b?x=1"),
    );

    test!(
        query_multiple_segments,
        uri = "/a/b/c?x=1&y=2",
        prefix = "/a/b",
        expected = Some("/c?x=1&y=2"),
    );

    test!(
        absolute_form,
        uri = "http://example.com/a/b?x=1",
        prefix = "/a",
        expected = Some("http://example.com/b?x=1"),
    );

    test!(
        absolute_form_without_path,
        uri = "http://example.com?x=1",
        prefix = "/",
        expected = Some(""),
    );

    test!(
        single_segment,
        uri = "/a",
        prefix = "/a",
        expected = Some(""),
    );

    test!(
        single_segment_root_uri,
        uri = "/",
        prefix = "/a",
        expected = None,
    );

    // the prefix is empty, so removing it should have no effect
    test!(
        single_segment_root_prefix,
        uri = "/a",
        prefix = "/",
        expected = Some("/a"),
    );

    test!(
        single_segment_no_match,
        uri = "/a",
        prefix = "/b",
        expected = None,
    );

    test!(
        single_segment_trailing_slash,
        uri = "/a/",
        prefix = "/a/",
        expected = Some(""),
    );

    test!(
        single_segment_trailing_slash_2,
        uri = "/a",
        prefix = "/a/",
        expected = None,
    );

    test!(
        single_segment_trailing_slash_3,
        uri = "/a/",
        prefix = "/a",
        expected = Some("/"),
    );

    test!(
        multi_segment,
        uri = "/a/b",
        prefix = "/a",
        expected = Some("/b"),
    );

    test!(
        multi_segment_2,
        uri = "/b/a",
        prefix = "/a",
        expected = None,
    );

    test!(
        multi_segment_3,
        uri = "/a",
        prefix = "/a/b",
        expected = None,
    );

    test!(
        multi_segment_4,
        uri = "/a/b",
        prefix = "/b",
        expected = None,
    );

    test!(
        multi_segment_trailing_slash,
        uri = "/a/b/",
        prefix = "/a/b/",
        expected = Some(""),
    );

    test!(
        multi_segment_trailing_slash_2,
        uri = "/a/b",
        prefix = "/a/b/",
        expected = None,
    );

    test!(
        multi_segment_trailing_slash_3,
        uri = "/a/b/",
        prefix = "/a/b",
        expected = Some("/"),
    );

    test!(param_0, uri = "/", prefix = "/{param}", expected = Some(""),);

    test!(
        param_1,
        uri = "/a",
        prefix = "/{param}",
        expected = Some(""),
    );

    test!(
        param_2,
        uri = "/a/b",
        prefix = "/{param}",
        expected = Some("/b"),
    );

    test!(
        param_3,
        uri = "/b/a",
        prefix = "/{param}",
        expected = Some("/a"),
    );

    test!(
        param_4,
        uri = "/a/b",
        prefix = "/a/{param}",
        expected = Some(""),
    );

    test!(
        param_5,
        uri = "/b/a",
        prefix = "/a/{param}",
        expected = None,
    );

    test!(
        param_6,
        uri = "/a/b",
        prefix = "/{param}/a",
        expected = None,
    );

    test!(
        param_7,
        uri = "/b/a",
        prefix = "/{param}/a",
        expected = Some(""),
    );

    test!(
        param_8,
        uri = "/a/b/c",
        prefix = "/a/{param}/c",
        expected = Some(""),
    );

    test!(
        param_9,
        uri = "/c/b/a",
        prefix = "/a/{param}/c",
        expected = None,
    );

    test!(
        param_10,
        uri = "/a/",
        prefix = "/{param}",
        expected = Some("/"),
    );

    test!(param_11, uri = "/a", prefix = "/{param}/", expected = None,);

    test!(
        param_12,
        uri = "/a/",
        prefix = "/{param}/",
        expected = Some(""),
    );

    test!(
        param_13,
        uri = "/a/a",
        prefix = "/a/",
        expected = Some("/a"),
    );

    #[quickcheck]
    fn does_not_panic(uri_and_prefix: UriAndPrefix) -> bool {
        let UriAndPrefix { uri, prefix } = uri_and_prefix;
        strip_prefix(&uri, &prefix);
        true
    }

    #[test]
    fn count_captures_counts_correctly() {
        assert_eq!(count_captures("/index.html"), 0);
        assert_eq!(count_captures("/api/v{version}"), 1);
        assert_eq!(count_captures("/api/{version}/users/{id}"), 2);
        assert_eq!(count_captures("/{{brackets}}/{version}/users/{id}"), 2);
    }

    #[derive(Clone, Debug)]
    struct UriAndPrefix {
        uri: Uri,
        prefix: String,
    }

    impl Arbitrary for UriAndPrefix {
        fn arbitrary(g: &mut quickcheck::Gen) -> Self {
            let mut uri = String::new();
            let mut prefix = String::new();

            let size = u8_between(1, 20, g);

            for _ in 0..size {
                let segment = ascii_alphanumeric(g);

                uri.push('/');
                uri.push_str(&segment);

                prefix.push('/');

                let make_matching_segment = bool::arbitrary(g);
                let make_capture = bool::arbitrary(g);

                match (make_matching_segment, make_capture) {
                    (_, true) => {
                        prefix.push_str(":a");
                    }
                    (true, false) => {
                        prefix.push_str(&segment);
                    }
                    (false, false) => {
                        prefix.push_str(&ascii_alphanumeric(g));
                    }
                }
            }

            if bool::arbitrary(g) {
                uri.push('/');
            }

            if bool::arbitrary(g) {
                prefix.push('/');
            }

            Self {
                uri: uri.parse().unwrap(),
                prefix,
            }
        }
    }

    fn ascii_alphanumeric(g: &mut quickcheck::Gen) -> String {
        #[derive(Clone)]
        struct AsciiAlphanumeric(String);

        impl Arbitrary for AsciiAlphanumeric {
            fn arbitrary(g: &mut quickcheck::Gen) -> Self {
                let mut out = String::new();

                let size = u8_between(1, 20, g) as usize;

                while out.len() < size {
                    let c = char::arbitrary(g);
                    if c.is_ascii_alphanumeric() {
                        out.push(c);
                    }
                }
                Self(out)
            }
        }

        let out = AsciiAlphanumeric::arbitrary(g).0;
        assert!(!out.is_empty());
        out
    }

    fn u8_between(lower: u8, upper: u8, g: &mut quickcheck::Gen) -> u8 {
        loop {
            let size = u8::arbitrary(g);
            if size > lower && size <= upper {
                break size;
            }
        }
    }
}
