//! `GET /api/v1/artwork/{id}`: images for the phone (ARCHITECTURE §8).
//!
//! NOT MOUNTED ANYWHERE YET. No server listens today, and this route must never
//! be served without authentication: whoever mounts `artwork_router` has to wrap
//! it in the paired-device check (ticket #79, cookie and `Origin` rules of
//! ARCHITECTURE §12). Until then it is only exercised by tests, through
//! `tower::ServiceExt::oneshot`, with no open port.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use om_core::{ArtworkId, ArtworkStore};

pub const ARTWORK_ROUTE: &str = "/api/v1/artwork/{id}";

/// Router with the store as its state. Merge it into the authenticated part of
/// the API, never into a public one.
pub fn artwork_router(store: Arc<dyn ArtworkStore>) -> Router {
    Router::new()
        .route(ARTWORK_ROUTE, get(artwork))
        .with_state(store)
}

async fn artwork(State(store): State<Arc<dyn ArtworkStore>>, Path(id): Path<String>) -> Response {
    // A malformed id answers like an unknown one: the route does not reveal what
    // shape of id is valid, and nothing unvalidated reaches the store.
    let Ok(id) = ArtworkId::parse(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match store.get(&id).await {
        Ok(Some(image)) => (
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static(image.content_type),
                ),
                // The id is the hash of the content: it can never change.
                (
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("private, max-age=31536000, immutable"),
                ),
                (
                    HeaderName::from_static("x-content-type-options"),
                    HeaderValue::from_static("nosniff"),
                ),
            ],
            image.bytes,
        )
            .into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => {
            eprintln!("artwork {id}: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}
