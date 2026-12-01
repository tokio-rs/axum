use super::*;
use std::collections::HashMap;
use tower_http::services::ServeDir;

#[crate::test]
async fn nesting_apps() {
    let api_routes = Router::new()
        .route(
            "/users",
            get(|| async { "users#index" }).post(|| async { "users#create" }),
        )
        .route(
            "/users/{id}",
            get(
                |params: extract::Path<HashMap<String, String>>| async move {
                    format!(
                        "{}: users#show ({})",
                        params.get("version").unwrap(),
                        params.get("id").unwrap()
                    )
                },
            ),
        )
        .route(
            "/games/{id}",
            get(
                |params: extract::Path<HashMap<String, String>>| async move {
                    format!(
                        "{}: games#show ({})",
                        params.get("version").unwrap(),
                        params.get("id").unwrap()
                    )
                },
            ),
        );

    let app = Router::new()
        .route("/", get(|| async { "hi" }))
        .nest("/{version}/api", api_routes);

    let client = TestClient::new(app);

    let res = client.get("/").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "hi");

    let res = client.get("/v0/api/users").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "users#index");

    let res = client.get("/v0/api/users/123").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "v0: users#show (123)");

    let res = client.get("/v0/api/games/123").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "v0: games#show (123)");
}

#[crate::test]
async fn wrong_method_nest() {
    let nested_app = Router::new().route("/", get(|| async {}));
    let app = Router::new().nest("/foo", nested_app);

    let client = TestClient::new(app);

    let res = client.get("/foo").await;
    assert_eq!(res.status(), StatusCode::OK);

    let res = client.post("/foo").await;
    assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(res.headers()[ALLOW], "GET,HEAD");

    let res = client.patch("/foo/bar").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[test]
#[should_panic(expected = "Nesting at the root is no longer supported. Use merge instead.")]
fn nest_router_at_root() {
    let nested = Router::new().route("/foo", get(|| async {}));
    let _: Router = Router::new().nest("/", nested);
}

#[test]
#[should_panic(expected = "Nesting at the root is no longer supported. Use merge instead.")]
fn nest_router_at_empty_path() {
    let nested = Router::new().route("/foo", get(|| async {}));
    let _: Router = Router::new().nest("", nested);
}

#[test]
#[should_panic(
    expected = "Nesting at the root is no longer supported. Use fallback_service instead."
)]
fn nest_service_at_root() {
    let _: Router = Router::new().nest_service("/", get(|| async {}));
}

#[test]
#[should_panic(
    expected = "Nesting at the root is no longer supported. Use fallback_service instead."
)]
fn nest_service_at_empty_path() {
    let _: Router = Router::new().nest_service("", get(|| async {}));
}

#[test]
#[should_panic(expected = "Nesting paths must start with a `/`.")]
fn nest_no_slash() {
    let _: Router = Router::new().nest("x", Router::new());
}

#[test]
#[should_panic(expected = "Nesting paths must start with a `/`.")]
fn nest_service_no_slash() {
    let _: Router = Router::new().nest_service("x", get(|| async {}));
}

#[crate::test]
#[should_panic(expected = "Nesting paths must not end with a `/`.")]
async fn nest_no_ending_slash() {
    let _: Router = Router::new().nest("/x/", Router::new());
}

#[crate::test]
async fn nested_url_extractor() {
    let app = Router::new().nest(
        "/foo",
        Router::new().nest(
            "/bar",
            Router::new()
                .route("/baz", get(|uri: Uri| async move { uri.to_string() }))
                .route(
                    "/qux",
                    get(|req: Request| async move { req.uri().to_string() }),
                ),
        ),
    );

    let client = TestClient::new(app);

    let res = client.get("/foo/bar/baz").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "/baz");

    let res = client.get("/foo/bar/qux").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "/qux");
}

#[crate::test]
async fn nested_url_original_extractor() {
    let app = Router::new().nest(
        "/foo",
        Router::new().nest(
            "/bar",
            Router::new().route(
                "/baz",
                get(|uri: extract::OriginalUri| async move { uri.0.to_string() }),
            ),
        ),
    );

    let client = TestClient::new(app);

    let res = client.get("/foo/bar/baz").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "/foo/bar/baz");
}

#[crate::test]
async fn nested_service_sees_stripped_uri() {
    let app = Router::new().nest(
        "/foo",
        Router::new().nest(
            "/bar",
            Router::new().route_service(
                "/baz",
                service_fn(|req: Request| async move {
                    let body = Body::from(req.uri().to_string());
                    Ok::<_, Infallible>(Response::new(body))
                }),
            ),
        ),
    );

    let client = TestClient::new(app);

    let res = client.get("/foo/bar/baz").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "/baz");
}

#[crate::test]
async fn nest_static_file_server() {
    let app = Router::new().nest_service("/static", ServeDir::new("."));

    let client = TestClient::new(app);

    let res = client.get("/static/README.md").await;
    assert_eq!(res.status(), StatusCode::OK);
}

#[crate::test]
async fn nested_multiple_routes() {
    let app = Router::new()
        .nest(
            "/api",
            Router::new()
                .route("/users", get(|| async { "users" }))
                .route("/teams", get(|| async { "teams" })),
        )
        .route("/", get(|| async { "root" }));

    let client = TestClient::new(app);

    assert_eq!(client.get("/").await.text().await, "root");
    assert_eq!(client.get("/api/users").await.text().await, "users");
    assert_eq!(client.get("/api/teams").await.text().await, "teams");
}

#[crate::test]
async fn multiple_top_level_nests() {
    let app = Router::new()
        .nest(
            "/one",
            Router::new().route("/route", get(|| async { "one" })),
        )
        .nest(
            "/two",
            Router::new().route("/route", get(|| async { "two" })),
        );

    let client = TestClient::new(app);

    assert_eq!(client.get("/one/route").await.text().await, "one");
    assert_eq!(client.get("/two/route").await.text().await, "two");
}

#[crate::test]
#[should_panic(expected = "Invalid route: nested routes cannot contain wildcards (*)")]
async fn nest_cannot_contain_wildcards() {
    _ = Router::<()>::new().nest("/one/{*rest}", Router::new());
}

fn assert_nest_wildcard_error(prefix: &str, result: std::thread::Result<Router>) {
    let panic = result.expect_err("nesting at a wildcard prefix must panic");
    let message = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied());
    assert_eq!(
        message,
        Some("Invalid route: nested routes cannot contain wildcards (*)"),
        "prefix: {prefix:?}",
    );
}

const WILDCARD_NEST_PREFIXES: &[&str] = &[
    "/{*rest}",
    "/foo{*rest}",
    "/{*rest}}}",
    "/{{{*rest}",
    "/prefix{{literal}}{*rest}",
    "/{{{{{*rest}}}",
    "/api/{version}/files{*rest}",
    "/é{*rest}",
];

#[test]
fn nest_wildcard_prefixes_are_rejected() {
    for &prefix in WILDCARD_NEST_PREFIXES {
        for root_route in [false, true] {
            let result = std::panic::catch_unwind(|| {
                let inner = if root_route {
                    Router::new().route("/", get(|| async {}))
                } else {
                    Router::new()
                };
                Router::new().nest(prefix, inner)
            });
            assert_nest_wildcard_error(prefix, result);
        }
    }
}

#[test]
fn nest_wildcard_service_prefixes_are_rejected() {
    for &prefix in WILDCARD_NEST_PREFIXES {
        let result =
            std::panic::catch_unwind(|| Router::new().nest_service(prefix, get(|| async {})));
        assert_nest_wildcard_error(prefix, result);
    }
}

#[test]
fn nest_wildcard_escaped_literals_are_accepted() {
    for prefix in [
        "/{{*rest}}",
        "/prefix{{*rest}}",
        "/{{{{*rest}}}}",
        "/{{prefix}}/{{*rest}}",
        "/{capture}/{{*rest}}",
        "/foo{capture}x{{suffix}}",
        "/{{{capture}",
        "/{capture}}}",
        "/literal*",
    ] {
        let _: Router = Router::new().nest(prefix, Router::new().route("/", get(|| async {})));
        let _: Router = Router::new().nest_service(prefix, get(|| async {}));
    }
}

#[crate::test]
async fn outer_middleware_still_see_whole_url() {
    #[derive(Clone)]
    struct SetUriExtension<S>(S);

    #[derive(Clone)]
    struct Uri(http::Uri);

    impl<S, B> Service<Request<B>> for SetUriExtension<S>
    where
        S: Service<Request<B>>,
    {
        type Response = S::Response;
        type Error = S::Error;
        type Future = S::Future;

        fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
            self.0.poll_ready(cx)
        }

        fn call(&mut self, mut req: Request<B>) -> Self::Future {
            let uri = Uri(req.uri().clone());
            req.extensions_mut().insert(uri);
            self.0.call(req)
        }
    }

    async fn handler(Extension(Uri(middleware_uri)): Extension<Uri>) -> impl IntoResponse {
        middleware_uri.to_string()
    }

    let app = Router::new()
        .route("/", get(handler))
        .route("/foo", get(handler))
        .route("/foo/bar", get(handler))
        .nest("/one", Router::new().route("/two", get(handler)))
        .fallback(handler)
        .layer(tower::layer::layer_fn(SetUriExtension));

    let client = TestClient::new(app);

    assert_eq!(client.get("/").await.text().await, "/");
    assert_eq!(client.get("/foo").await.text().await, "/foo");
    assert_eq!(client.get("/foo/bar").await.text().await, "/foo/bar");
    assert_eq!(client.get("/not-found").await.text().await, "/not-found");
    assert_eq!(client.get("/one/two").await.text().await, "/one/two");
}

#[crate::test]
async fn nest_at_capture() {
    let api_routes = Router::new().route(
        "/{b}",
        get(|Path((a, b)): Path<(String, String)>| async move { format!("a={a} b={b}") }),
    );

    let app = Router::new().nest("/{a}", api_routes);

    let client = TestClient::new(app);

    let res = client.get("/foo/bar").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "a=foo b=bar");
}

// Not `crate::test` because `nest_service` would fail.
#[tokio::test]
async fn nest_at_prefix_capture() {
    let empty_routes = Router::new();
    let api_routes = Router::new().route(
        "/{b}",
        get(|Path((a, b)): Path<(String, String)>| async move { format!("a={a} b={b}") }),
    );

    let app = Router::new()
        .nest("/x{a}x", api_routes)
        .nest("/xax", empty_routes);

    let client = TestClient::new(app);

    let res = client.get("/xax/bar").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "a=a b=bar");
}

#[tokio::test]
async fn nest_service_at_prefix_capture() {
    let empty_routes = Router::new();
    let api_routes = Router::new().route(
        "/{b}",
        get(|Path((a, b)): Path<(String, String)>| async move { format!("a={a} b={b}") }),
    );

    let app = Router::new()
        .nest_service("/x{a}", api_routes)
        .nest_service("/xa", empty_routes);

    let client = TestClient::new(app);

    let res = client.get("/xa/bar").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn nest_service_at_prefix_suffix_capture() {
    let empty_routes = Router::new();
    let api_routes = Router::new().route(
        "/{b}",
        get(|Path((a, b)): Path<(String, String)>| async move { format!("a={a} b={b}") }),
    );

    let app = Router::new()
        .nest_service("/x{a}x", api_routes)
        .nest_service("/xax", empty_routes);

    let client = TestClient::new(app);

    let res = client.get("/xax/bar").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[crate::test]
async fn nest_with_and_without_trailing() {
    let app = Router::new().nest_service("/foo", get(|| async {}));

    let client = TestClient::new(app);

    let res = client.get("/foo").await;
    assert_eq!(res.status(), StatusCode::OK);

    let res = client.get("/foo/").await;
    assert_eq!(res.status(), StatusCode::OK);

    let res = client.get("/foo/bar").await;
    assert_eq!(res.status(), StatusCode::OK);
}

macro_rules! nested_route_test {
    (
        $name:ident,
        // the path we nest the inner router at
        nest = $nested_path:literal,
        // the route the inner router accepts
        route = $route_path:literal,
        // the route we expect to be able to call
        expected = $expected_path:literal $(,)?
    ) => {
        #[crate::test]
        async fn $name() {
            let inner = Router::new().route($route_path, get(|| async {}));
            let app = Router::new().nest($nested_path, inner);
            let client = TestClient::new(app);
            let res = client.get($expected_path).await;
            let status = res.status();
            assert_eq!(status, StatusCode::OK, "Router");
        }
    };
}

nested_route_test!(nest_1, nest = "/a", route = "/", expected = "/a");
nested_route_test!(nest_2, nest = "/a", route = "/a", expected = "/a/a");
nested_route_test!(nest_3, nest = "/a", route = "/a/", expected = "/a/a/");

#[crate::test]
async fn colon_in_nested_route() {
    let router = Router::<()>::new().nest(
        "/:foo",
        Router::new().route("/foo", get(|| async { "foo" })),
    );

    let client = TestClient::new(router);

    let res = client.get("/:foo/foo").await;
    let body = res.text().await;
    assert_eq!(body, "foo");
}

#[crate::test]
async fn asterisk_in_nested_route() {
    let router = Router::<()>::new().nest(
        "/*foo",
        Router::new().route("/foo", get(|| async { "foo" })),
    );

    let client = TestClient::new(router);

    let res = client.get("/*foo/foo").await;
    let body = res.text().await;
    assert_eq!(body, "foo");
}

#[crate::test]
async fn nesting_router_with_fallback() {
    let nested = Router::new().fallback(|| async { "nested" });
    let router = Router::new().route("/{x}/{y}", get(|| async { "two segments" }));

    let client = TestClient::new(router.nest("/nest", nested));

    let res = client.get("/a/b").await;
    let body = res.text().await;
    assert_eq!(body, "two segments");

    let res = client.get("/nest/b").await;
    let body = res.text().await;
    assert_eq!(body, "nested");
}

#[crate::test]
async fn defining_missing_routes_in_nested_router() {
    let router = Router::new()
        .route("/nest/before", get(|| async { "before" }))
        .nest(
            "/nest",
            Router::new()
                .route("/mid", get(|| async { "nested mid" }))
                .fallback(|| async { "nested fallback" }),
        )
        .route("/nest/after", get(|| async { "after" }));

    let client = TestClient::new(router);

    let res = client.get("/nest/before").await;
    let body = res.text().await;
    assert_eq!(body, "before");

    let res = client.get("/nest/after").await;
    let body = res.text().await;
    assert_eq!(body, "after");

    let res = client.get("/nest/mid").await;
    let body = res.text().await;
    assert_eq!(body, "nested mid");

    let res = client.get("/nest/fallback").await;
    let body = res.text().await;
    assert_eq!(body, "nested fallback");
}

#[test]
#[should_panic(
    expected = "Overlapping method route. Handler for `GET /nest/override` already exists"
)]
fn overriding_by_nested_router() {
    _ = Router::<()>::new()
        .route("/nest/override", get(|| async { "outer" }))
        .nest(
            "/nest",
            Router::new().route("/override", get(|| async { "inner" })),
        );
}

#[test]
#[should_panic(
    expected = "Overlapping method route. Handler for `GET /nest/override` already exists"
)]
fn overriding_nested_router_() {
    _ = Router::<()>::new()
        .nest(
            "/nest",
            Router::new().route("/override", get(|| async { "inner" })),
        )
        .route("/nest/override", get(|| async { "outer" }));
}

// This is just documenting current state, not intended behavior.
#[crate::test]
async fn overriding_nested_service_router() {
    let router = Router::new()
        .route("/nest/before", get(|| async { "outer" }))
        .nest_service(
            "/nest",
            Router::new()
                .route("/before", get(|| async { "inner" }))
                .route("/after", get(|| async { "inner" })),
        )
        .route("/nest/after", get(|| async { "outer" }));

    let client = TestClient::new(router);

    let res = client.get("/nest/before").await;
    let body = res.text().await;
    assert_eq!(body, "outer");

    let res = client.get("/nest/after").await;
    let body = res.text().await;
    assert_eq!(body, "outer");
}

#[crate::test]
async fn root_only_nested_router() {
    let nested = Router::new()
        .route("/", get(|| async { "slash" }))
        .without_slash_route();

    let router = Router::new().nest("/nest", nested);

    let client = TestClient::new(router);

    let res = client.get("/nest").await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.text().await;
    assert_eq!(body, "slash");

    let res = client.get("/nest/").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[crate::test]
async fn slash_only_nested_router() {
    let nested = Router::new()
        .route("/", get(|| async { "slash" }))
        .without_root_route();

    let router = Router::new().nest("/nest", nested);

    let client = TestClient::new(router);

    let res = client.get("/nest").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    let res = client.get("/nest/").await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.text().await;
    assert_eq!(body, "slash");
}

#[crate::test]
async fn root_and_slash_nested_router() {
    let nested = Router::new()
        .route("/", get(|| async { "slash" }))
        .add_slash_handler_to_root_route();

    let router = Router::new().nest("/nest", nested);

    let client = TestClient::new(router);

    let res = client.get("/nest").await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.text().await;
    assert_eq!(body, "slash");

    let res = client.get("/nest/").await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.text().await;
    assert_eq!(body, "slash");
}

#[crate::test]
async fn explicit_root_route_nested_router() {
    let nested = Router::new()
        .route("/", get(|| async { "slash" }))
        .route_root(get(|| async { "root" }));

    let router = Router::new().nest("/nest", nested);

    let client = TestClient::new(router);

    let res = client.get("/nest").await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.text().await;
    assert_eq!(body, "root");

    let res = client.get("/nest/").await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.text().await;
    assert_eq!(body, "slash");
}

#[crate::test]
async fn default_nesting_behavior() {
    let nested = Router::new().route("/", get(|| async { "slash" }));

    let router = Router::new().nest("/nest", nested);

    let client = TestClient::new(router);

    let res = client.get("/nest").await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.text().await;
    assert_eq!(body, "slash");

    let res = client.get("/nest/").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[cfg(all(feature = "original-uri", feature = "matched-path"))]
#[crate::test]
async fn explicit_root_route_extractors() {
    use crate::extract::MatchedPath;
    use crate::extract::NestedPath;
    use crate::extract::OriginalUri;

    let nested = Router::new().route_root(get(
        |OriginalUri(original_uri): OriginalUri,
         MatchedPath(matched_path): MatchedPath,
         nested_path: NestedPath| async move {
            format!("{original_uri} {matched_path} {}", nested_path.as_str())
        },
    ));

    let router = Router::new().nest("/nest", nested);

    let client = TestClient::new(router);

    let res = client.get("/nest").await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.text().await;
    assert_eq!(body, "/nest /nest /nest");
}
