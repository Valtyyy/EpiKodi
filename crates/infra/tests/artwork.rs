//! `FileArtworkStore` on a temp directory, with images generated in memory and
//! a local HTTP server for downloads. Nothing leaves 127.0.0.1 (hard rule 8).

use std::io::Cursor;
use std::sync::Arc;

use image::{ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};
use infra::FileArtworkStore;
use om_core::{ArtworkError, ArtworkId, ArtworkKind, ArtworkStore, Settings, SettingsView};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn store_in(dir: &tempfile::TempDir) -> FileArtworkStore {
    FileArtworkStore::new(
        dir.path().join("artwork"),
        SettingsView::fixed(Settings::default()),
    )
    .unwrap()
}

/// A gradient, so that resizing and JPEG have something to chew on.
fn gradient(width: u32, height: u32) -> RgbImage {
    RgbImage::from_fn(width, height, |x, y| {
        Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
    })
}

fn encode(image: &image::DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, format).unwrap();
    out.into_inner()
}

fn png(width: u32, height: u32) -> Vec<u8> {
    encode(&gradient(width, height).into(), ImageFormat::Png)
}

fn files_in(dir: &tempfile::TempDir) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.path().join("artwork"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn same_image_gets_the_same_id_and_one_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let a = store
        .store_bytes(ArtworkKind::Poster, png(600, 900))
        .await
        .unwrap();
    let b = store
        .store_bytes(ArtworkKind::Poster, png(600, 900))
        .await
        .unwrap();
    assert_eq!(a, b);
    assert_eq!(files_in(&dir), vec![format!("{}.jpg", a.id)]);
}

#[tokio::test]
async fn id_is_the_sha256_of_the_stored_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let stored = store
        .store_bytes(ArtworkKind::Cover, png(300, 300))
        .await
        .unwrap();
    let on_disk = std::fs::read(
        dir.path()
            .join("artwork")
            .join(format!("{}.jpg", stored.id)),
    )
    .unwrap();
    let digest: String = Sha256::digest(&on_disk)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(stored.id.as_str(), digest);
}

#[tokio::test]
async fn large_images_are_shrunk_into_the_box_of_their_kind() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    for (kind, source, expected) in [
        (ArtworkKind::Poster, (1000, 1500), (500, 750)),
        // Width is the binding side; the aspect ratio is kept.
        (ArtworkKind::Poster, (1000, 1000), (500, 500)),
        (ArtworkKind::Backdrop, (1920, 1080), (1280, 720)),
        (ArtworkKind::Cover, (900, 900), (600, 600)),
        (ArtworkKind::Thumb, (800, 450), (400, 225)),
        (ArtworkKind::Photo, (600, 900), (300, 450)),
    ] {
        let stored = store
            .store_bytes(kind, png(source.0, source.1))
            .await
            .unwrap();
        assert_eq!((stored.width, stored.height), expected, "{kind:?}");
        // What is reported is what is on disk.
        let image = store.get(&stored.id).await.unwrap().unwrap();
        let decoded = image::load_from_memory(&image.bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), expected, "{kind:?}");
    }
}

#[tokio::test]
async fn small_images_are_never_enlarged() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let stored = store
        .store_bytes(ArtworkKind::Poster, png(100, 150))
        .await
        .unwrap();
    assert_eq!((stored.width, stored.height), (100, 150));
}

#[tokio::test]
async fn stored_file_is_a_jpeg_served_with_its_content_type() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let webp = encode(&gradient(64, 64).into(), ImageFormat::WebP);
    let stored = store.store_bytes(ArtworkKind::Thumb, webp).await.unwrap();
    let image = store.get(&stored.id).await.unwrap().unwrap();
    assert_eq!(image.content_type, "image/jpeg");
    assert_eq!(
        image::guess_format(&image.bytes).unwrap(),
        ImageFormat::Jpeg
    );
}

#[tokio::test]
async fn transparency_is_flattened_onto_black() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let transparent = RgbaImage::from_pixel(32, 32, Rgba([255, 255, 255, 0]));
    let bytes = encode(&transparent.into(), ImageFormat::Png);
    let stored = store.store_bytes(ArtworkKind::Thumb, bytes).await.unwrap();
    let image = store.get(&stored.id).await.unwrap().unwrap();
    let pixel = image::load_from_memory(&image.bytes).unwrap().to_rgb8()[(16, 16)];
    assert!(pixel.0.iter().all(|c| *c < 8), "{pixel:?}");
}

#[tokio::test]
async fn non_images_are_rejected_and_leave_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let truncated = png(200, 200)[..40].to_vec();
    for bytes in [b"<html>not an image</html>".to_vec(), Vec::new(), truncated] {
        assert_eq!(
            store.store_bytes(ArtworkKind::Poster, bytes).await,
            Err(ArtworkError::NotAnImage)
        );
    }
    assert!(!dir.path().join("artwork").exists());
}

#[tokio::test]
async fn oversized_input_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir).with_max_download(1_000);
    assert_eq!(
        store.store_bytes(ArtworkKind::Poster, vec![0; 1_001]).await,
        Err(ArtworkError::TooLarge)
    );
}

#[tokio::test]
async fn decompression_bomb_is_rejected_before_allocation() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    // A few hundred bytes of PNG that declare a 13 000 px wide canvas.
    let flat = RgbImage::from_pixel(13_000, 2, Rgb([9, 9, 9]));
    let bytes = encode(&flat.into(), ImageFormat::Png);
    assert!(bytes.len() < 10_000);
    assert_eq!(
        store.store_bytes(ArtworkKind::Backdrop, bytes).await,
        Err(ArtworkError::TooLarge)
    );
}

#[tokio::test]
async fn unknown_ids_are_absent_not_errors() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let id = ArtworkId::parse(&"ab".repeat(32)).unwrap();
    assert!(store.get(&id).await.unwrap().is_none());
    assert!(!store.exists(&id).await.unwrap());
}

#[tokio::test]
async fn images_survive_a_restart_without_network() {
    let dir = tempfile::tempdir().unwrap();
    let stored = store_in(&dir)
        .store_bytes(ArtworkKind::Poster, png(600, 900))
        .await
        .unwrap();
    // A new store on the same directory: what the next launch sees.
    let again = store_in(&dir);
    assert!(again.exists(&stored.id).await.unwrap());
    assert!(again.get(&stored.id).await.unwrap().is_some());
}

#[tokio::test]
async fn nothing_but_the_final_file_is_left_after_a_write() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(store_in(&dir));
    // Concurrent writers of the same image race on the same final name.
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let store = store.clone();
        tasks.push(tokio::spawn(async move {
            store.store_bytes(ArtworkKind::Poster, png(520, 760)).await
        }));
    }
    let mut ids = Vec::new();
    for task in tasks {
        ids.push(task.await.unwrap().unwrap().id);
    }
    ids.dedup();
    assert_eq!(ids.len(), 1);
    assert_eq!(files_in(&dir), vec![format!("{}.jpg", ids[0])]);
}

#[tokio::test]
async fn files_live_under_the_injected_root_only() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    store
        .store_bytes(ArtworkKind::Poster, png(50, 50))
        .await
        .unwrap();
    let top: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(top, vec![std::ffi::OsString::from("artwork")]);
}

#[tokio::test]
async fn unwritable_root_is_a_retryable_storage_error() {
    let dir = tempfile::tempdir().unwrap();
    // A file where the directory should be.
    std::fs::write(dir.path().join("artwork"), b"x").unwrap();
    let store = store_in(&dir);
    let error = store
        .store_bytes(ArtworkKind::Poster, png(20, 20))
        .await
        .unwrap_err();
    assert!(matches!(error, ArtworkError::Storage(_)), "{error:?}");
    assert!(error.is_retryable());
}

#[tokio::test]
async fn offline_store_serves_stored_images_and_refuses_downloads() {
    let dir = tempfile::tempdir().unwrap();
    let stored = store_in(&dir)
        .store_bytes(ArtworkKind::Poster, png(60, 90))
        .await
        .unwrap();
    let offline = FileArtworkStore::offline(
        dir.path().join("artwork"),
        SettingsView::fixed(Settings::default()),
    );
    assert!(offline.get(&stored.id).await.unwrap().is_some());
    let error = offline
        .store_url(ArtworkKind::Poster, "https://image.tmdb.org/t/p/w500/a.jpg")
        .await
        .unwrap_err();
    assert!(matches!(error, ArtworkError::Unreachable(_)), "{error:?}");
    assert!(error.is_retryable());
}

// Downloads.

struct Reply {
    status: u16,
    body: Vec<u8>,
    headers: Vec<(&'static str, &'static str)>,
}

impl Reply {
    fn ok(body: Vec<u8>) -> Self {
        Self::with_status(200, body)
    }

    fn with_status(status: u16, body: Vec<u8>) -> Self {
        Self {
            status,
            body,
            headers: Vec::new(),
        }
    }
}

/// Serves `handler(path)` on a free local port; returns its base URL.
async fn serve(handler: impl Fn(&str) -> Reply + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let handler = handler.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&buf).into_owned();
                let path = head
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_owned();
                let reply = handler(&path);
                let mut out = format!(
                    "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                    reply.status,
                    reply.body.len()
                );
                for (name, value) in reply.headers {
                    out.push_str(&format!("{name}: {value}\r\n"));
                }
                out.push_str("\r\n");
                let _ = stream.write_all(out.as_bytes()).await;
                let _ = stream.write_all(&reply.body).await;
            });
        }
    });
    base
}

#[tokio::test]
async fn downloads_resizes_and_stores_by_url() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let source = png(600, 900);
    let base = serve(move |_| Reply::ok(source.clone())).await;
    let stored = store
        .store_url(ArtworkKind::Poster, &format!("{base}/t/p/w500/a.jpg"))
        .await
        .unwrap();
    assert_eq!((stored.width, stored.height), (500, 750));
    // The same bytes handed over directly give the same id.
    let direct = store
        .store_bytes(ArtworkKind::Poster, png(600, 900))
        .await
        .unwrap();
    assert_eq!(direct.id, stored.id);
}

#[tokio::test]
async fn http_failures_are_mapped_to_retryable_or_final_errors() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let base = serve(|path| match path {
        "/gone" => Reply::with_status(404, Vec::new()),
        "/down" => Reply::with_status(503, Vec::new()),
        "/slow" => Reply {
            headers: vec![("Retry-After", "7")],
            ..Reply::with_status(429, Vec::new())
        },
        "/html" => Reply::ok(b"<html>login</html>".to_vec()),
        _ => Reply::with_status(500, Vec::new()),
    })
    .await;
    let get = async |p: &str| {
        store
            .store_url(ArtworkKind::Poster, &format!("{base}{p}"))
            .await
    };

    let gone = get("/gone").await.unwrap_err();
    assert_eq!(gone, ArtworkError::Missing(404));
    assert!(!gone.is_retryable());

    let down = get("/down").await.unwrap_err();
    assert_eq!(down, ArtworkError::Server(503));
    assert!(down.is_retryable());

    assert_eq!(
        get("/slow").await.unwrap_err(),
        ArtworkError::RateLimited {
            retry_after_secs: Some(7)
        }
    );
    assert_eq!(get("/html").await.unwrap_err(), ArtworkError::NotAnImage);
}

#[tokio::test]
async fn unreachable_server_is_retryable() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    // A port that was just freed: connection refused.
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let error = store
        .store_url(
            ArtworkKind::Poster,
            &format!("http://127.0.0.1:{port}/a.jpg"),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, ArtworkError::Unreachable(_)), "{error:?}");
    assert!(error.is_retryable());
}

#[tokio::test]
async fn oversized_download_is_rejected_by_header_and_by_counting() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir).with_max_download(10_000);
    let base = serve(|_| Reply::ok(vec![7; 20_000])).await;
    assert_eq!(
        store
            .store_url(ArtworkKind::Poster, &format!("{base}/big"))
            .await,
        Err(ArtworkError::TooLarge)
    );
}

#[tokio::test]
async fn only_http_urls_are_fetched() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    for url in ["file:///etc/passwd", "ftp://host/a.jpg", "not a url", ""] {
        let error = store.store_url(ArtworkKind::Poster, url).await.unwrap_err();
        assert!(
            matches!(error, ArtworkError::InvalidUrl(_)),
            "{url}: {error:?}"
        );
    }
}
