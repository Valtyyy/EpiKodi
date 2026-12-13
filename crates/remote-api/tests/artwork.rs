//! The artwork route, through `tower::oneshot`: no open port.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use om_core::testing::MemoryArtworkStore;
use om_core::{ArtworkError, ArtworkKind, ArtworkStore};
use remote_api::artwork_router;
use tower::ServiceExt;

async fn get(store: Arc<MemoryArtworkStore>, uri: &str) -> axum::http::Response<Body> {
    artwork_router(store)
        .oneshot(Request::get(uri).body(Body::empty()).unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn known_id_is_served_with_its_content_type() {
    let store = Arc::new(MemoryArtworkStore::default());
    let stored = store
        .store_bytes(ArtworkKind::Poster, b"jpeg bytes".to_vec())
        .await
        .unwrap();
    let response = get(store, &format!("/api/v1/artwork/{}", stored.id)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert!(
        response.headers()[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"jpeg bytes");
}

#[tokio::test]
async fn unknown_and_malformed_ids_are_404() {
    let store = Arc::new(MemoryArtworkStore::default());
    for id in [
        "a".repeat(64),
        "..%2F..%2Fetc%2Fpasswd".to_owned(),
        "..".to_owned(),
        "abc".to_owned(),
        "A".repeat(64),
    ] {
        let response = get(store.clone(), &format!("/api/v1/artwork/{id}")).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{id}");
    }
}

#[tokio::test]
async fn storage_failure_is_a_500_without_details() {
    let store = Arc::new(MemoryArtworkStore::default());
    let stored = store
        .store_bytes(ArtworkKind::Poster, b"x".to_vec())
        .await
        .unwrap();
    store.fail_with(ArtworkError::Storage("/home/secret/path".into()));
    let response = get(store, &format!("/api/v1/artwork/{}", stored.id)).await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert!(body.is_empty());
}

#[tokio::test]
async fn only_get_is_allowed() {
    let store = Arc::new(MemoryArtworkStore::default());
    let response = artwork_router(store)
        .oneshot(
            Request::post(format!("/api/v1/artwork/{}", "a".repeat(64)))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
}
