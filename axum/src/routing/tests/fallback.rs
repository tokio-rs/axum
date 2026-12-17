use super::*;
use crate::middleware::{map_request, map_response};

#[crate::test]
async fn basic() {
    let app = Router::new()
        .route("/foo", get(|| async {}))
        .fallback(|| async { "fallback" });

    let client = TestClient::new(app);

    assert_eq!(client.get("/foo").await.status(), StatusCode::OK);

    let res = client.get("/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "fallback");
}

#[crate::test]
async fn nest() {
    let app = Router::new()
        .nest("/foo", Router::new().route("/bar", get(|| async {})))
        .fallback(|| async { "fallback" });

    let client = TestClient::new(app);

    assert_eq!(client.get("/foo/bar").await.status(), StatusCode::OK);

    let res = client.get("/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "fallback");
}

#[crate::test]
async fn two() {
    let app = Router::new()
        .route("/first", get(|| async {}))
        .route("/second", get(|| async {}))
        .fallback(get(|| async { "fallback" }));
    let client = TestClient::new(app);
    let res = client.get("/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "fallback");
}

#[crate::test]
async fn or() {
    let one = Router::new().route("/one", get(|| async {}));
    let two = Router::new().route("/two", get(|| async {}));

    let app = one.merge(two).fallback(|| async { "fallback" });

    let client = TestClient::new(app);

    assert_eq!(client.get("/one").await.status(), StatusCode::OK);
    assert_eq!(client.get("/two").await.status(), StatusCode::OK);

    let res = client.get("/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "fallback");
}

#[crate::test]
async fn fallback_accessing_state() {
    let app = Router::new()
        .fallback(|State(state): State<&'static str>| async move { state })
        .with_state("state");

    let client = TestClient::new(app);

    let res = client.get("/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "state");
}

async fn inner_fallback() -> impl IntoResponse {
    (StatusCode::NOT_FOUND, "inner")
}

async fn outer_fallback() -> impl IntoResponse {
    (StatusCode::NOT_FOUND, "outer")
}

#[crate::test]
async fn nested_router_inherits_fallback() {
    let inner = Router::new();
    let app = Router::new().nest("/foo", inner).fallback(outer_fallback);

    let client = TestClient::new(app);

    let res = client.get("/foo/bar").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "outer");
}

#[crate::test]
async fn doesnt_inherit_fallback_if_overridden() {
    let inner = Router::new().fallback(inner_fallback);
    let app = Router::new().nest("/foo", inner).fallback(outer_fallback);

    let client = TestClient::new(app);

    let res = client.get("/foo/bar").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "outer");
}

#[crate::test]
async fn deeply_nested_inherit_from_top() {
    let app = Router::new()
        .nest("/foo", Router::new().nest("/bar", Router::new()))
        .fallback(outer_fallback);

    let client = TestClient::new(app);

    let res = client.get("/foo/bar/baz").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "outer");
}

#[crate::test]
async fn deeply_nested_inherit_from_middle() {
    let app = Router::new().nest(
        "/foo",
        Router::new()
            .nest("/bar", Router::new())
            .fallback(outer_fallback),
    );

    let client = TestClient::new(app);

    let res = client.get("/foo/bar/baz").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "outer");
}

#[crate::test]
async fn with_middleware_on_inner_fallback() {
    async fn never_called<B>(_: Request<B>) -> Request<B> {
        panic!("should never be called")
    }

    let inner = Router::new().layer(map_request(never_called));
    let app = Router::new().nest("/foo", inner).fallback(outer_fallback);

    let client = TestClient::new(app);

    let res = client.get("/foo/bar").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "outer");
}

#[crate::test]
async fn also_inherits_default_layered_fallback() {
    async fn set_header<B>(mut res: Response<B>) -> Response<B> {
        res.headers_mut()
            .insert("x-from-fallback", "1".parse().unwrap());
        res
    }

    let inner = Router::new();
    let app = Router::new()
        .nest("/foo", inner)
        .fallback(outer_fallback)
        .layer(map_response(set_header));

    let client = TestClient::new(app);

    let res = client.get("/foo/bar").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.headers()["x-from-fallback"], "1");
    assert_eq!(res.text().await, "outer");
}

#[crate::test]
async fn nest_fallback_on_inner() {
    let app = Router::new()
        .nest(
            "/foo",
            Router::new()
                .route("/", get(|| async {}))
                .fallback(|| async { (StatusCode::NOT_FOUND, "inner fallback") }),
        )
        .fallback(|| async { (StatusCode::NOT_FOUND, "outer fallback") });

    let client = TestClient::new(app);

    let res = client.get("/foo/not-found").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner fallback");
}

// https://github.com/tokio-rs/axum/issues/1931
#[crate::test]
async fn doesnt_panic_if_used_with_nested_router() {
    async fn handler() {}

    let routes_static =
        Router::new().nest_service("/foo", crate::routing::get_service(handler.into_service()));

    let routes_all = Router::new().fallback_service(routes_static);

    let client = TestClient::new(routes_all);

    let res = client.get("/foo/bar").await;
    assert_eq!(res.status(), StatusCode::OK);
}

#[crate::test]
async fn issue_2072() {
    let nested_routes = Router::new().fallback(inner_fallback);

    let app = Router::new()
        .nest("/nested", nested_routes)
        .merge(Router::new());

    let client = TestClient::new(app);

    let res = client.get("/nested/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "");
}

#[crate::test]
async fn issue_2072_outer_fallback_before_merge() {
    let nested_routes = Router::new().fallback(inner_fallback);

    let app = Router::new()
        .nest("/nested", nested_routes)
        .fallback(outer_fallback)
        .merge(Router::new());

    let client = TestClient::new(app);

    let res = client.get("/nested/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "outer");
}

#[crate::test]
async fn issue_2072_outer_fallback_after_merge() {
    let nested_routes = Router::new().fallback(inner_fallback);

    let app = Router::new()
        .nest("/nested", nested_routes)
        .merge(Router::new())
        .fallback(outer_fallback);

    let client = TestClient::new(app);

    let res = client.get("/nested/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "outer");
}

#[crate::test]
async fn merge_router_with_fallback_into_nested_router_with_fallback() {
    let nested_routes = Router::new().fallback(inner_fallback);

    let app = Router::new()
        .nest("/nested", nested_routes)
        .merge(Router::new().fallback(outer_fallback));

    let client = TestClient::new(app);

    let res = client.get("/nested/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "outer");
}

#[crate::test]
async fn merging_nested_router_with_fallback_into_router_with_fallback() {
    let nested_routes = Router::new().fallback(inner_fallback);

    let app = Router::new()
        .fallback(outer_fallback)
        .merge(Router::new().nest("/nested", nested_routes));

    let client = TestClient::new(app);

    let res = client.get("/nested/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "outer");
}

#[crate::test]
async fn merge_empty_into_router_with_fallback() {
    let app = Router::new().fallback(outer_fallback).merge(Router::new());

    let client = TestClient::new(app);

    let res = client.get("/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "outer");
}

#[crate::test]
async fn merge_router_with_fallback_into_empty() {
    let app = Router::new().merge(Router::new().fallback(outer_fallback));

    let client = TestClient::new(app);

    let res = client.get("/does-not-exist").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "outer");
}

#[crate::test]
async fn mna_fallback_not_405() {
    let app = Router::new()
        .route("/path", get(|| async { "path" }))
        .method_not_allowed_fallback(|| async { (http::StatusCode::NOT_FOUND, "Not Found") });

    let client = TestClient::new(app);
    let method_not_allowed_fallback = client.post("/path").await;

    assert_eq!(
        method_not_allowed_fallback.status(),
        http::StatusCode::NOT_FOUND
    );
    assert_eq!(method_not_allowed_fallback.headers().get(ALLOW), None);
    assert_eq!(method_not_allowed_fallback.text().await, "Not Found");
}

#[crate::test]
async fn mna_fallback_with_existing_fallback() {
    let app = Router::new()
        .route(
            "/",
            get(|| async { "test" }).fallback(|| async { "index fallback" }),
        )
        .route("/path", get(|| async { "path" }))
        .method_not_allowed_fallback(|| async { "method not allowed fallback" });

    let client = TestClient::new(app);
    let index_fallback = client.post("/").await;
    let method_not_allowed_fallback = client.post("/path").await;

    assert_eq!(index_fallback.text().await, "index fallback");
    assert_eq!(
        method_not_allowed_fallback.text().await,
        "method not allowed fallback"
    );
}

#[crate::test]
async fn mna_fallback_with_state() {
    let app = Router::new()
        .route("/", get(|| async { "index" }))
        .method_not_allowed_fallback(|State(state): State<&'static str>| async move { state })
        .with_state("state");

    let client = TestClient::new(app);
    let res = client.post("/").await;
    assert_eq!(res.text().await, "state");
}

#[crate::test]
async fn mna_fallback_with_unused_state() {
    let app = Router::new()
        .route("/", get(|| async { "index" }))
        .with_state(())
        .method_not_allowed_fallback(|| async move { "bla" });

    let client = TestClient::new(app);
    let res = client.post("/").await;
    assert_eq!(res.text().await, "bla");
}

#[crate::test]
async fn state_isnt_cloned_too_much_with_fallback() {
    let state = CountingCloneableState::new();

    let app = Router::new()
        .fallback(|_: State<CountingCloneableState>| async {})
        .with_state(state.clone());

    let client = TestClient::new(app);

    // ignore clones made during setup
    state.setup_done();

    client.get("/does-not-exist").await;

    assert_eq!(state.count(), 3);
}

#[crate::test]
async fn nest_fallback_on_inner_trailing_slash() {
    let with_root = Router::new()
        .route("/", get(|| async { "root" }))
        .fallback(inner_fallback);

    let without_root = Router::new().fallback(inner_fallback);

    let app = Router::new().fallback(outer_fallback);
    let app = app.nest("/with-root", with_root);
    let app = app.nest("/without-root", without_root);

    let client = TestClient::new(app);

    let res = client.get("/with-root").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "root");

    let res = client.get("/with-root/").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/with-root/missing").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/without-root").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/without-root/").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/without-root/missing").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/missing").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "outer");
}

#[crate::test]
async fn nest_fallback_without_root_route() {
    let with_slash = Router::new()
        .route("/", get(|| async { "slash" }))
        .fallback(inner_fallback)
        .without_root_route();

    let without_slash = Router::new().fallback(inner_fallback).without_root_route();

    let app = Router::new().fallback(outer_fallback);
    let app = app.nest("/with-slash", with_slash);
    let app = app.nest("/without-slash", without_slash);

    let client = TestClient::new(app);

    let res = client.get("/with-slash").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/with-slash/").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "slash");

    let res = client.get("/with-slash/missing").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/without-slash").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/without-slash/").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/missing").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "outer");
}

#[crate::test]
async fn nest_fallback_service_root_and_slash() {
    let svc = || {
        service_fn(|_req: Request| async {
            Ok::<_, Infallible>((StatusCode::NOT_FOUND, "inner service").into_response())
        })
    };

    let root_only = Router::new()
        .route("/", get(|| async { "root" }))
        .fallback_service(svc());

    let slash_only = Router::new()
        .route("/", get(|| async { "slash" }))
        .fallback_service(svc())
        .without_root_route();

    let app = Router::new().fallback(outer_fallback);
    let app = app.nest("/root", root_only);
    let app = app.nest("/slash", slash_only);

    let client = TestClient::new(app);

    let res = client.get("/root").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "root");

    let res = client.get("/root/").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner service");

    let res = client.get("/slash").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner service");

    let res = client.get("/slash/").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "slash");
}

#[tokio::test]
async fn nest_fallback_with_state_layer_and_extractors() {
    async fn set_header<B>(mut res: Response<B>) -> Response<B> {
        res.headers_mut()
            .insert("x-inner-layer", "1".parse().unwrap());
        res
    }

    async fn stateful_fallback(
        State(state): State<&'static str>,
        nested_path: extract::NestedPath,
        #[cfg(feature = "matched-path")] matched_path: Option<extract::MatchedPath>,
    ) -> impl IntoResponse {
        #[cfg(feature = "matched-path")]
        assert!(matched_path.is_none());

        (
            StatusCode::NOT_FOUND,
            format!("{state}:{}", nested_path.as_str()),
        )
    }

    let root_only = Router::new()
        .route("/", get(|| async { "root" }))
        .fallback(stateful_fallback)
        .layer(map_response(set_header));

    let slash_only = Router::new()
        .route("/", get(|| async { "slash" }))
        .fallback(stateful_fallback)
        .layer(map_response(set_header))
        .without_root_route();

    let captured = Router::new()
        .route("/", get(|| async { "captured root" }))
        .fallback(|Path(org): Path<String>| async move {
            (StatusCode::NOT_FOUND, format!("captured:{org}"))
        });

    let app = Router::new()
        .nest("/root", root_only)
        .nest("/slash", slash_only)
        .nest("/org/{org}", captured)
        .fallback(outer_fallback)
        .with_state("shared");

    let client = TestClient::new(app);

    let res = client.get("/root/").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.headers()["x-inner-layer"], "1");
    assert_eq!(res.text().await, "shared:/root");

    let res = client.get("/slash").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.headers()["x-inner-layer"], "1");
    assert_eq!(res.text().await, "shared:/slash");

    let res = client.get("/org/acme/").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "captured:acme");
}

#[crate::test]
async fn nest_fallback_deeply_nested_and_wildcard() {
    let with_wildcard = Router::new()
        .route("/", get(|| async { "root" }))
        .route("/{*wild}", get(|| async { "wild" }))
        .fallback(inner_fallback);

    let deep = Router::new().nest(
        "/b",
        Router::new()
            .route("/", get(|| async { "deep root" }))
            .fallback(inner_fallback),
    );

    let app = Router::new().fallback(outer_fallback);
    let app = app.nest("/wild", with_wildcard);
    let app = app.nest("/a", deep);

    let client = TestClient::new(app);

    let res = client.get("/wild").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "root");

    let res = client.get("/wild/").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/wild/anything").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "wild");

    let res = client.get("/a/b").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "deep root");

    let res = client.get("/a/b/").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/a/b/missing").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");
}

#[crate::test]
async fn nest_fallback_with_route_root() {
    let nested = Router::new()
        .fallback(inner_fallback)
        .route_root(get(|| async { "root" }));

    let app = Router::new().fallback(outer_fallback);
    let app = app.nest("/foo", nested);

    let client = TestClient::new(app);

    let res = client.get("/foo").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await, "root");

    let res = client.get("/foo/").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/foo/missing").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "inner");

    let res = client.get("/missing").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.text().await, "outer");
}

#[test]
#[should_panic(
    expected = r#"Invalid route "/foo/": Insertion failed due to conflict with previously registered route: /foo/"#
)]
fn nest_fallback_conflicts_with_outer_slash_route_before_nest() {
    let _app: Router<()> = Router::new()
        .route("/foo/", get(|| async { "outer slash" }))
        .nest(
            "/foo",
            Router::new()
                .route("/", get(|| async { "inner root" }))
                .fallback(inner_fallback),
        );
}

#[test]
#[should_panic(
    expected = r#"Invalid route "/foo/": Insertion failed due to conflict with previously registered route: /foo/"#
)]
fn nest_fallback_conflicts_with_outer_slash_route_after_nest() {
    let _app: Router<()> = Router::new()
        .nest(
            "/foo",
            Router::new()
                .route("/", get(|| async { "inner root" }))
                .fallback(inner_fallback),
        )
        .route("/foo/", get(|| async { "outer slash" }));
}

#[test]
#[should_panic(
    expected = r#"Invalid route "/foo/": Insertion failed due to conflict with previously registered route: /foo/"#
)]
fn nest_fallback_service_conflicts_with_outer_slash_route_before_nest() {
    let svc = service_fn(|_req: Request| async {
        Ok::<_, Infallible>((StatusCode::NOT_FOUND, "inner service").into_response())
    });

    let _app: Router<()> = Router::new()
        .route("/foo/", get(|| async { "outer slash" }))
        .nest(
            "/foo",
            Router::new()
                .route("/", get(|| async { "inner root" }))
                .fallback_service(svc),
        );
}

#[test]
#[should_panic(
    expected = r#"Invalid route "/foo/": Insertion failed due to conflict with previously registered route: /foo/"#
)]
fn nest_fallback_service_conflicts_with_outer_slash_route_after_nest() {
    let svc = service_fn(|_req: Request| async {
        Ok::<_, Infallible>((StatusCode::NOT_FOUND, "inner service").into_response())
    });

    let _app: Router<()> = Router::new()
        .nest(
            "/foo",
            Router::new()
                .route("/", get(|| async { "inner root" }))
                .fallback_service(svc),
        )
        .route("/foo/", get(|| async { "outer slash" }));
}

#[test]
#[should_panic(
    expected = r#"Invalid route "/foo": Insertion failed due to conflict with previously registered route: /foo"#
)]
fn nest_fallback_without_root_route_conflicts_with_outer_root_route_before_nest() {
    let _app: Router<()> = Router::new()
        .route("/foo", get(|| async { "outer root" }))
        .nest(
            "/foo",
            Router::new()
                .route("/", get(|| async { "inner slash" }))
                .fallback(inner_fallback)
                .without_root_route(),
        );
}

#[test]
#[should_panic(
    expected = r#"Invalid route "/foo": Insertion failed due to conflict with previously registered route: /foo"#
)]
fn nest_fallback_without_root_route_conflicts_with_outer_root_route_after_nest() {
    let _app: Router<()> = Router::new()
        .nest(
            "/foo",
            Router::new()
                .route("/", get(|| async { "inner slash" }))
                .fallback(inner_fallback)
                .without_root_route(),
        )
        .route("/foo", get(|| async { "outer root" }));
}

#[test]
#[should_panic(
    expected = r#"Invalid route "/foo": Insertion failed due to conflict with previously registered route: /foo"#
)]
fn nest_fallback_service_without_root_route_conflicts_with_outer_root_route_before_nest() {
    let svc = service_fn(|_req: Request| async {
        Ok::<_, Infallible>((StatusCode::NOT_FOUND, "inner service").into_response())
    });

    let _app: Router<()> = Router::new()
        .route("/foo", get(|| async { "outer root" }))
        .nest(
            "/foo",
            Router::new()
                .route("/", get(|| async { "inner slash" }))
                .fallback_service(svc)
                .without_root_route(),
        );
}

#[test]
#[should_panic(
    expected = r#"Invalid route "/foo": Insertion failed due to conflict with previously registered route: /foo"#
)]
fn nest_fallback_service_without_root_route_conflicts_with_outer_root_route_after_nest() {
    let svc = service_fn(|_req: Request| async {
        Ok::<_, Infallible>((StatusCode::NOT_FOUND, "inner service").into_response())
    });

    let _app: Router<()> = Router::new()
        .nest(
            "/foo",
            Router::new()
                .route("/", get(|| async { "inner slash" }))
                .fallback_service(svc)
                .without_root_route(),
        )
        .route("/foo", get(|| async { "outer root" }));
}

#[test]
#[should_panic(
    expected = r#"Invalid route "/foo/": Insertion failed due to conflict with previously registered route: /foo/"#
)]
fn merge_nested_fallback_conflicts_with_outer_slash_route_first() {
    let one: Router<()> = Router::new().route("/foo/", get(|| async { "outer slash" }));
    let two = Router::new().nest(
        "/foo",
        Router::new()
            .route("/", get(|| async { "inner root" }))
            .fallback(inner_fallback),
    );
    let _app = one.merge(two);
}

#[test]
#[should_panic(
    expected = r#"Invalid route "/foo/": Insertion failed due to conflict with previously registered route: /foo/"#
)]
fn merge_nested_fallback_conflicts_with_outer_slash_route_second() {
    let one: Router<()> = Router::new().nest(
        "/foo",
        Router::new()
            .route("/", get(|| async { "inner root" }))
            .fallback(inner_fallback),
    );
    let two = Router::new().route("/foo/", get(|| async { "outer slash" }));
    let _app = one.merge(two);
}

#[tokio::test]
async fn nest_fallback_outer_layer_and_oneshot_head() {
    async fn set_header<B>(mut res: Response<B>) -> Response<B> {
        res.headers_mut()
            .insert("x-outer-layer", "1".parse().unwrap());
        res
    }

    let app = Router::new()
        .nest(
            "/foo",
            Router::new()
                .route("/", get(|| async { "root" }))
                .fallback(inner_fallback),
        )
        .layer(map_response(set_header));

    let res = app
        .clone()
        .oneshot(Request::builder().uri("/foo/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.headers()["x-outer-layer"], "1");
    let body = http_body_util::BodyExt::collect(res.into_body())
        .await
        .unwrap()
        .to_bytes();
    assert_eq!(&body[..], b"inner");

    let res = app
        .oneshot(
            Request::builder()
                .method(Method::HEAD)
                .uri("/foo/")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.headers()["x-outer-layer"], "1");
    assert_eq!(res.headers()[CONTENT_LENGTH], "5");
    let body = http_body_util::BodyExt::collect(res.into_body())
        .await
        .unwrap()
        .to_bytes();
    assert!(body.is_empty());
}
