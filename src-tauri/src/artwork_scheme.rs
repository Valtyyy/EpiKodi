//! `artwork://` URI scheme: serves stored images to the TV webview by id.
//!
//! On Linux a webview URL is `artwork://localhost/<id>`. The id is validated
//! before the store sees it, so a hostile path never becomes a file name. The
//! store arrives through Tauri state, which is filled in `setup`, before the
//! window (and so any request) exists.

use std::sync::Arc;

use om_core::{ArtworkId, ArtworkStore};
use tauri::Manager;
use tauri::http::{Method, Response, StatusCode, header};

pub const SCHEME: &str = "artwork";

pub fn register<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder.register_asynchronous_uri_scheme_protocol(SCHEME, |ctx, request, responder| {
        let store = ctx
            .app_handle()
            .try_state::<Arc<dyn ArtworkStore>>()
            .map(|state| state.inner().clone());
        let (method, path) = (request.method().clone(), request.uri().path().to_owned());
        tauri::async_runtime::spawn(async move {
            responder.respond(serve(store.as_deref(), &method, &path).await);
        });
    })
}

/// `path` is the URL path, `/<id>`.
async fn serve(store: Option<&dyn ArtworkStore>, method: &Method, path: &str) -> Response<Vec<u8>> {
    if method != Method::GET {
        return status(StatusCode::METHOD_NOT_ALLOWED);
    }
    let Some(store) = store else {
        return status(StatusCode::SERVICE_UNAVAILABLE);
    };
    // Malformed and unknown ids look the same.
    let Ok(id) = ArtworkId::parse(path.trim_start_matches('/')) else {
        return status(StatusCode::NOT_FOUND);
    };
    match store.get(&id).await {
        Ok(Some(image)) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, image.content_type)
            // The id is the hash of the content: it can never change.
            .header(header::CACHE_CONTROL, "max-age=31536000, immutable")
            .header("x-content-type-options", "nosniff")
            .body(image.bytes)
            .unwrap_or_else(|_| status(StatusCode::INTERNAL_SERVER_ERROR)),
        Ok(None) => status(StatusCode::NOT_FOUND),
        Err(e) => {
            eprintln!("artwork {id}: {e}");
            status(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

fn status(code: StatusCode) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = code;
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use om_core::testing::MemoryArtworkStore;
    use om_core::{ArtworkError, ArtworkKind};

    async fn stored(store: &MemoryArtworkStore) -> ArtworkId {
        store
            .store_bytes(ArtworkKind::Poster, b"jpeg".to_vec())
            .await
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn known_id_is_200_with_content_type_and_bytes() {
        let store = MemoryArtworkStore::default();
        let id = stored(&store).await;
        let response = serve(Some(&store), &Method::GET, &format!("/{id}")).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/jpeg");
        assert_eq!(response.body(), b"jpeg");
    }

    #[tokio::test]
    async fn unknown_or_malformed_ids_are_404() {
        let store = MemoryArtworkStore::default();
        for path in [
            format!("/{}", "a".repeat(64)),
            "/".to_owned(),
            "/../../etc/passwd".to_owned(),
            "/..%2F..%2Fetc%2Fpasswd".to_owned(),
            format!("/{}/extra", "a".repeat(64)),
        ] {
            let response = serve(Some(&store), &Method::GET, &path).await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }

    #[tokio::test]
    async fn other_methods_missing_store_and_failures_are_refused() {
        let store = MemoryArtworkStore::default();
        let id = stored(&store).await;
        let path = format!("/{id}");
        assert_eq!(
            serve(Some(&store), &Method::POST, &path).await.status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
        assert_eq!(
            serve(None, &Method::GET, &path).await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        store.fail_with(ArtworkError::Storage("disk".into()));
        let failed = serve(Some(&store), &Method::GET, &path).await;
        assert_eq!(failed.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(failed.body().is_empty());
    }
}
