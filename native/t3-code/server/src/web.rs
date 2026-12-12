//! Serve the Rust/Wasm client from the same origin as the protocol host.
use crate::Shared;
use axum::{
    Router,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};

pub const BUNDLED: bool = cfg!(t3_bundled_web);

pub(crate) fn routes() -> Router<Shared> {
    let routes = Router::new()
        .route("/", get(index))
        .route("/pair", get(index))
        .route("/guest", get(index))
        .route("/thread/{thread}", get(index))
        .route("/threads/{environment}/{thread}", get(activity_link))
        .route("/settings", get(index))
        .route(
            "/t3/ui.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../../web/ui.css"),
                )
            }),
        );
    #[cfg(t3_bundled_web)]
    let routes = routes
        .route(
            "/t3/t3.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_bytes!(concat!(env!("T3_BUNDLED_WEB"), "/t3.js")).as_slice(),
                )
            }),
        )
        .route(
            "/t3/t3_bg.wasm",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "application/wasm")],
                    include_bytes!(concat!(env!("T3_BUNDLED_WEB"), "/t3_bg.wasm")).as_slice(),
                )
            }),
        );
    routes
}
async fn activity_link(
    axum::extract::State(host): axum::extract::State<Shared>,
    axum::extract::Path((env, _)): axum::extract::Path<(String, String)>,
) -> Response {
    if env != host.database.environment {
        return StatusCode::NOT_FOUND.into_response();
    }
    index().await
}
async fn index() -> Response {
    if !BUNDLED {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "The web client is not bundled. Run scripts/build-web and rebuild the T3 host.",
        )
            .into_response();
    }
    let policy = "default-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'; frame-src 'self' blob:; connect-src 'self'; img-src 'self' blob: data:; media-src 'self' blob:; style-src 'self' 'unsafe-inline'; script-src 'self' 'wasm-unsafe-eval'";
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CONTENT_SECURITY_POLICY, policy),
            (
                axum::http::HeaderName::from_static("x-robots-tag"),
                "noindex, nofollow",
            ),
        ],
        include_str!("../../web/index.html"),
    )
        .into_response()
}
