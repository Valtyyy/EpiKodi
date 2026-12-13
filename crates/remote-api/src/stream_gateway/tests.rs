use std::net::IpAddr;
use std::sync::Mutex;

use axum::http::{HeaderName, Request};
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use http_body_util::BodyExt;
use om_core::testing::{MemorySourceProvider, PlaybackFixture, RecordingUiBridge};
use om_core::{
    EventBus, HealthPolicy, PlaybackLocator, PlayerCommand, SettingsView, SourceEntry,
    SourceHealth, SourceKind, SourceRegistry,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tower::ServiceExt;

use super::*;

const MOVIE: &str = "Films/heat.mkv";

/// Two and a half chunks, so a full read spans several `read_at` calls.
fn movie_bytes() -> Vec<u8> {
    (0..CHUNK_SIZE * 5 / 2).map(|i| (i % 251) as u8).collect()
}

struct Harness {
    gateway: LoopbackStreamGateway,
    logs: Arc<Mutex<Vec<String>>>,
    data: Vec<u8>,
}

impl Harness {
    fn new() -> Self {
        let logs = Arc::new(Mutex::new(Vec::new()));
        let gateway = LoopbackStreamGateway::with_log({
            let logs = logs.clone();
            Arc::new(move |line| logs.lock().unwrap().push(line.to_owned()))
        });
        Self {
            gateway,
            logs,
            data: movie_bytes(),
        }
    }

    fn provider(&self) -> Arc<dyn SourceProvider> {
        let provider = MemorySourceProvider::default();
        provider.put(MOVIE, &self.data, 1);
        Arc::new(provider)
    }

    async fn open(&self) -> PlayTarget {
        self.open_with(self.provider(), self.data.len() as u64)
            .await
    }

    async fn open_with(&self, provider: Arc<dyn SourceProvider>, size: u64) -> PlayTarget {
        self.gateway
            .open(provider, EntryRef::new(MOVIE).unwrap(), size)
            .await
            .unwrap()
    }

    /// Through the router, without a socket.
    async fn send(&self, method: Method, uri: &str, range: Option<&str>) -> Response {
        let mut request = Request::builder().method(method).uri(uri);
        if let Some(range) = range {
            request = request.header(header::RANGE, range);
        }
        router(self.gateway.sessions.clone())
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn get(&self, target: &PlayTarget, range: Option<&str>) -> Response {
        self.send(Method::GET, &uri(target), range).await
    }

    fn logs(&self) -> Vec<String> {
        self.logs.lock().unwrap().clone()
    }
}

/// The path and query mpv would request.
fn uri(target: &PlayTarget) -> String {
    let url = target.to_mpv_arg();
    let rest = url.strip_prefix("http://127.0.0.1:").expect("loopback");
    rest[rest.find('/').unwrap()..].to_owned()
}

fn token(target: &PlayTarget) -> String {
    uri(target).strip_prefix("/stream/").unwrap().to_owned()
}

fn text(response: &Response, name: HeaderName) -> Option<&str> {
    response
        .headers()
        .get(name)
        .map(|value| value.to_str().unwrap())
}

async fn body(response: Response) -> Vec<u8> {
    response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec()
}

/// A raw HTTP/1.1 exchange over a real socket: what mpv does.
async fn fetch(addr: SocketAddr, path: &str, extra: &str) -> (String, Vec<u8>) {
    exchange(addr, "GET", path, extra).await
}

async fn exchange(addr: SocketAddr, method: &str, path: &str, extra: &str) -> (String, Vec<u8>) {
    let mut socket = TcpStream::connect(addr).await.unwrap();
    let request =
        format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n{extra}\r\n");
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    socket.read_to_end(&mut response).await.unwrap();
    let split = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a response head");
    let head = String::from_utf8(response[..split].to_vec()).unwrap();
    (head, response[split + 4..].to_vec())
}

#[tokio::test]
async fn listens_on_127_0_0_1_only_and_hands_out_a_loopback_target() {
    let h = Harness::new();
    let target = h.open().await;

    let addr = h.gateway.listen().await.unwrap();
    assert_eq!(addr.ip(), IpAddr::from(Ipv4Addr::LOCALHOST));
    assert_ne!(addr.port(), 0);
    let url = target.to_mpv_arg();
    assert!(
        url.starts_with(&format!("http://127.0.0.1:{}/stream/", addr.port())),
        "{url}"
    );
    // 256 random bits, hex: 64 characters.
    let token = token(&target);
    assert_eq!(token.len(), 64);
    assert!(token.bytes().all(|b| b.is_ascii_hexdigit()));
    // Bound once, kept for the next sessions.
    let next = h.open().await;
    assert_eq!(h.gateway.listen().await.unwrap(), addr);
    assert_ne!(token, self::token(&next));
}

#[tokio::test]
async fn serves_mpv_over_a_real_socket_with_a_range() {
    let h = Harness::new();
    let target = h.open().await;
    let addr = h.gateway.listen().await.unwrap();

    let (head, bytes) = fetch(addr, &uri(&target), "Range: bytes=1000-1999\r\n").await;
    assert!(head.starts_with("HTTP/1.1 206"), "{head}");
    assert!(head.contains(&format!("content-range: bytes 1000-1999/{}", h.data.len())));
    assert_eq!(bytes, h.data[1000..2000]);

    let (head, _) = fetch(addr, "/stream/nope", "").await;
    assert!(head.starts_with("HTTP/1.1 404"), "{head}");

    // hyper must keep the announced length on the wire for a `HEAD`: mpv
    // reads the size from it.
    let (head, bytes) = exchange(addr, "HEAD", &uri(&target), "").await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(
        head.contains(&format!("content-length: {}", h.data.len())),
        "{head}"
    );
    assert!(bytes.is_empty());
}

#[tokio::test]
async fn a_full_get_streams_the_whole_file_with_its_headers() {
    let h = Harness::new();
    let target = h.open().await;

    let response = h.get(&target, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let size = h.data.len().to_string();
    assert_eq!(text(&response, header::CONTENT_LENGTH), Some(size.as_str()));
    assert_eq!(text(&response, header::ACCEPT_RANGES), Some("bytes"));
    assert_eq!(
        text(&response, header::CONTENT_TYPE),
        Some("video/x-matroska")
    );
    assert_eq!(text(&response, header::CONTENT_RANGE), None);
    // Bounded chunks, never the whole file at once.
    let mut frames = response.into_body().into_data_stream();
    let mut received = Vec::new();
    while let Some(frame) = frames.next().await {
        let frame = frame.unwrap();
        assert!(frame.len() <= CHUNK_SIZE);
        received.extend_from_slice(&frame);
    }
    assert_eq!(received, h.data);
}

#[tokio::test]
async fn range_requests_answer_206_with_the_right_bytes() {
    let h = Harness::new();
    let target = h.open().await;
    let size = h.data.len();

    for (range, start, end) in [
        ("bytes=0-0", 0, 0),
        ("bytes=10-1033", 10, 1033),
        // Open-ended, across chunk boundaries: a seek.
        (
            &format!("bytes={}-", CHUNK_SIZE - 3) as &str,
            CHUNK_SIZE - 3,
            size - 1,
        ),
        // Suffix: mpv reads the end of a Matroska file for its index.
        ("bytes=-4096", size - 4096, size - 1),
        // A last byte past the end is clamped.
        (&format!("bytes=100-{}", size * 2), 100, size - 1),
    ] {
        let response = h.get(&target, Some(range)).await;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT, "{range}");
        assert_eq!(
            text(&response, header::CONTENT_RANGE),
            Some(format!("bytes {start}-{end}/{size}").as_str()),
            "{range}"
        );
        let length = (end - start + 1).to_string();
        assert_eq!(
            text(&response, header::CONTENT_LENGTH),
            Some(length.as_str())
        );
        assert_eq!(text(&response, header::ACCEPT_RANGES), Some("bytes"));
        assert_eq!(body(response).await, h.data[start..=end], "{range}");
    }
}

#[tokio::test]
async fn an_unsatisfiable_range_answers_416() {
    let h = Harness::new();
    let target = h.open().await;
    let size = h.data.len();

    for range in [
        format!("bytes={size}-"),
        "bytes=9-3".into(),
        "bytes=x".into(),
    ] {
        let response = h.get(&target, Some(&range)).await;
        assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(
            text(&response, header::CONTENT_RANGE),
            Some(format!("bytes */{size}").as_str())
        );
        assert_eq!(text(&response, header::ACCEPT_RANGES), Some("bytes"));
    }
}

#[tokio::test]
async fn head_gives_the_headers_without_reading_the_file() {
    let h = Harness::new();
    let counting = Arc::new(MemorySourceProvider::default());
    counting.put(MOVIE, &h.data, 1);
    // Reads would fail: a HEAD must not make any.
    counting.set_unreachable(true);
    let target = h.open_with(counting, h.data.len() as u64).await;

    let response = h.send(Method::HEAD, &uri(&target), None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let size = h.data.len().to_string();
    assert_eq!(text(&response, header::CONTENT_LENGTH), Some(size.as_str()));
    assert_eq!(text(&response, header::ACCEPT_RANGES), Some("bytes"));
    assert!(body(response).await.is_empty());

    let response = h.send(Method::HEAD, &uri(&target), Some("bytes=-10")).await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(text(&response, header::CONTENT_LENGTH), Some("10"));
    assert!(body(response).await.is_empty());
}

#[tokio::test]
async fn only_the_session_token_opens_the_stream() {
    let h = Harness::new();
    let target = h.open().await;
    let token = token(&target);
    let mut wrong = token.clone().into_bytes();
    wrong[63] = if wrong[63] == b'0' { b'1' } else { b'0' };
    let wrong = String::from_utf8(wrong).unwrap();

    for path in [
        format!("/stream/{wrong}"),
        format!("/stream/{}", &token[..32]),
        format!("/stream/{token}0"),
        format!("/stream/{}", token.to_uppercase()),
        "/stream/".into(),
        "/stream".into(),
        format!("/{token}"),
        "/".into(),
    ] {
        let response = h.send(Method::GET, &path, None).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        assert!(body(response).await.is_empty(), "no detail: {path}");
    }
    assert_eq!(h.get(&target, None).await.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_new_session_revokes_the_previous_token() {
    let h = Harness::new();
    let first = h.open().await;
    let second = h.open().await;

    assert_eq!(h.get(&first, None).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(h.get(&second, None).await.status(), StatusCode::OK);
}

#[tokio::test]
async fn close_and_revoke_invalidate_the_token() {
    let h = Harness::new();
    let target = h.open().await;
    h.gateway.close();
    assert_eq!(h.get(&target, None).await.status(), StatusCode::NOT_FOUND);

    // `revoke` only ends the session it names: a cancelled `play` must not
    // cut a newer one.
    let stale = target;
    let current = h.open().await;
    h.gateway.revoke(&stale);
    assert_eq!(h.get(&current, None).await.status(), StatusCode::OK);
    h.gateway.revoke(&current);
    assert_eq!(h.get(&current, None).await.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_revoked_session_ends_its_running_streams() {
    let h = Harness::new();
    let target = h.open().await;
    let response = h.get(&target, None).await;
    let mut frames = response.into_body().into_data_stream();
    assert_eq!(frames.next().await.unwrap().unwrap().len(), CHUNK_SIZE);

    h.gateway.close();

    assert!(frames.next().await.unwrap().is_err());
}

#[tokio::test]
async fn concurrent_streams_of_a_session_are_bounded() {
    let h = Harness::new();
    let target = h.open().await;
    let mut open = Vec::new();
    for _ in 0..STREAMS_PER_SESSION {
        let response = h.get(&target, None).await;
        assert_eq!(response.status(), StatusCode::OK);
        open.push(response);
    }
    let refused = h.get(&target, None).await;
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(text(&refused, header::ACCEPT_RANGES), Some("bytes"));
    // A connection mpv drops frees its place.
    drop(open.pop());
    assert_eq!(h.get(&target, None).await.status(), StatusCode::OK);
}

/// Serves `data`, then fails every read from `fail_from` on, like a share
/// going away mid-film.
struct FailingSource {
    data: Vec<u8>,
    fail_from: u64,
}

#[async_trait]
impl SourceProvider for FailingSource {
    async fn health(&self) -> SourceHealth {
        SourceHealth::Online
    }

    fn enumerate(&self) -> BoxStream<'_, Result<SourceEntry, SourceError>> {
        stream::empty().boxed()
    }

    async fn locate(&self, entry: &EntryRef) -> Result<PlaybackLocator, SourceError> {
        Ok(PlaybackLocator::Gateway {
            entry: entry.clone(),
            size: self.data.len() as u64,
        })
    }

    async fn read_at(
        &self,
        _: &EntryRef,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, SourceError> {
        if offset >= self.fail_from {
            return Err(SourceError::Unreachable(
                r"\\nas\films (secret-host)".into(),
            ));
        }
        let start = usize::try_from(offset).unwrap().min(self.data.len());
        let n = buf.len().min(self.data.len() - start);
        buf[..n].copy_from_slice(&self.data[start..start + n]);
        Ok(n)
    }
}

#[tokio::test]
async fn a_read_failure_mid_stream_cuts_the_body_and_counts_toward_health() {
    let h = Harness::new();
    let registry = SourceRegistry::new(
        SettingsView::fixed(Default::default()),
        EventBus::new(),
        Arc::new(RecordingUiBridge::default()),
        HealthPolicy {
            max_failures: 1,
            ..HealthPolicy::default()
        },
    );
    registry.register(
        "nas",
        Arc::new(FailingSource {
            data: h.data.clone(),
            fail_from: CHUNK_SIZE as u64,
        }),
    );
    // The guarded provider, as `PlaybackService` hands it over.
    let target = h
        .open_with(registry.provider("nas").unwrap(), h.data.len() as u64)
        .await;

    let response = h.get(&target, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut frames = response.into_body().into_data_stream();
    assert_eq!(frames.next().await.unwrap().unwrap(), h.data[..CHUNK_SIZE]);
    assert!(frames.next().await.unwrap().is_err(), "the body ends short");

    assert_eq!(registry.health("nas"), Some(SourceHealth::Unreachable));
    let logs = h.logs();
    assert!(
        logs.iter().any(|line| line.contains("source injoignable")),
        "{logs:?}"
    );
}

#[tokio::test]
async fn a_read_failure_closes_mpvs_connection_short_of_its_length() {
    let h = Harness::new();
    let failing = Arc::new(FailingSource {
        data: h.data.clone(),
        fail_from: CHUNK_SIZE as u64,
    });
    let target = h.open_with(failing, h.data.len() as u64).await;
    let addr = h.gateway.listen().await.unwrap();

    let (head, bytes) = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        fetch(addr, &uri(&target), ""),
    )
    .await
    .expect("the connection is closed, not left hanging");
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(head.contains(&format!("content-length: {}", h.data.len())));
    assert_eq!(bytes, h.data[..CHUNK_SIZE]);
}

#[tokio::test]
async fn a_file_shorter_than_announced_cuts_the_body() {
    let h = Harness::new();
    let target = h.open_with(h.provider(), h.data.len() as u64 + 10).await;

    let response = h.get(&target, Some("bytes=-20")).await;
    assert!(response.into_body().collect().await.is_err());
}

#[tokio::test]
async fn the_log_never_shows_a_token_a_path_or_the_share() {
    let h = Harness::new();
    let failing: Arc<dyn SourceProvider> = Arc::new(FailingSource {
        data: h.data.clone(),
        fail_from: 0,
    });
    let target = h.open_with(failing, h.data.len() as u64).await;
    let _ = body(h.send(Method::GET, "/stream/0123", None).await).await;
    let _ = h.get(&target, None).await.into_body().collect().await;
    let _ = h.open().await;
    let _ = h.get(&target, None).await;

    let logs = h.logs();
    assert!(!logs.is_empty());
    for line in logs {
        for secret in [token(&target).as_str(), "stream/", "heat", "nas", "secret"] {
            assert!(!line.contains(secret), "{line:?} shows {secret:?}");
        }
    }
}

#[tokio::test]
async fn a_share_work_plays_through_the_gateway_never_smb() {
    let gateway = Arc::new(LoopbackStreamGateway::new());
    let f = PlaybackFixture::empty(Some(gateway.clone())).await;
    let share = Arc::new(MemorySourceProvider::default());
    let data = movie_bytes();
    share.put(MOVIE, &data, 1);
    f.seed("nas", SourceKind::Smb, share, "m1", &[("f1", MOVIE, false)])
        .await;

    f.service.play("m1").await.unwrap();

    let commands = f.engine.commands();
    let Some(PlayerCommand::Load { target, .. }) = commands.last() else {
        panic!("{commands:?}");
    };
    let url = target.to_mpv_arg();
    let addr = gateway.listen().await.unwrap();
    assert!(
        url.starts_with(&format!("http://127.0.0.1:{}/stream/", addr.port())),
        "{url}"
    );
    assert!(!url.contains("smb"), "{url}");
    let (head, bytes) = fetch(addr, &uri(target), "Range: bytes=-100\r\n").await;
    assert!(head.starts_with("HTTP/1.1 206"), "{head}");
    assert_eq!(bytes, data[data.len() - 100..]);

    f.service.stop().await.unwrap();
    let (head, _) = fetch(addr, &uri(target), "").await;
    assert!(head.starts_with("HTTP/1.1 404"), "{head}");
}

#[test]
fn content_type_follows_the_extension() {
    let of = |path: &str| content_type(&EntryRef::new(path).unwrap());
    assert_eq!(of("a/b.MKV"), "video/x-matroska");
    assert_eq!(of("b.mp4"), "video/mp4");
    assert_eq!(of("b.webm"), "video/webm");
    assert_eq!(of("c.flac"), "audio/flac");
    assert_eq!(of("noext"), "application/octet-stream");
    assert_eq!(of("d.xyz"), "application/octet-stream");
}
