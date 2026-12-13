//! `MusicBrainzProvider` against hand-written MusicBrainz and Cover Art Archive
//! responses served by a local server. Nothing here leaves 127.0.0.1 (hard rule 8).
//!
//! Real time is used on purpose: with a paused tokio clock, the runtime would skip
//! reqwest's timeouts while the socket is still pending. The limiter's own timing
//! is covered with a paused clock in the module tests.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use infra::{MusicBrainzProvider, Pacing};
use om_core::{MetadataError, MusicMetadataProvider, Settings, SettingsView};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const DISCOVERY: &str = "f290f0e4-ab6c-4d7a-9e5b-7f3e2d1c0a11";
const DISCOVERY_GROUP: &str = "48117b82-5a4e-3d6f-a8c9-0e1f2a3b4c5d";
const DAFT_PUNK: &str = "056e4f3e-d505-4dad-8ec1-d04f521cbb56";

fn fixture(dir: &str, name: &str) -> String {
    let path = format!("{}/tests/fixtures/{dir}/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

struct Reply {
    status: u16,
    body: String,
    retry_after: Option<&'static str>,
    delay: Duration,
}

impl Reply {
    fn status(status: u16, body: String) -> Self {
        Self {
            status,
            body,
            retry_after: None,
            delay: Duration::ZERO,
        }
    }

    fn mb(name: &str) -> Self {
        Self::status(200, fixture("musicbrainz", name))
    }

    fn caa(name: &str) -> Self {
        Self::status(200, fixture("coverart", name))
    }

    fn mb_error(status: u16, name: &str) -> Self {
        Self::status(status, fixture("musicbrainz", name))
    }

    fn caa_not_found() -> Self {
        Self::status(404, fixture("coverart", "error_404.txt"))
    }

    fn retry_after(mut self, seconds: &'static str) -> Self {
        self.retry_after = Some(seconds);
        self
    }

    fn after(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

/// What the server saw of one request.
#[derive(Debug, Clone)]
struct Seen {
    path: String,
    query: String,
    user_agent: Option<String>,
    at: Instant,
}

impl Seen {
    /// Value of a query parameter, percent- and plus-decoded.
    fn param(&self, name: &str) -> Option<String> {
        self.query.split('&').find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key == name).then(|| decode(value))
        })
    }
}

fn decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
                out.push(u8::from_str_radix(hex, 16).unwrap());
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8(out).unwrap()
}

type Handler = dyn Fn(&Seen, usize) -> Reply + Send + Sync;

/// Serves MusicBrainz under `/ws/2` and the Cover Art Archive under `/caa`.
struct FakeServer {
    addr: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl FakeServer {
    /// `handler` gets the request and its 0-based rank among all requests.
    async fn start(handler: impl Fn(&Seen, usize) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let handler: Arc<Handler> = Arc::new(handler);
        let log = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let (handler, log) = (handler.clone(), log.clone());
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 2048];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let at = Instant::now();
                    let head = String::from_utf8_lossy(&buf).into_owned();
                    let target = head
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or_default();
                    let (path, query) = target.split_once('?').unwrap_or((target, ""));
                    let user_agent = head.lines().find_map(|l| {
                        let (name, value) = l.split_once(':')?;
                        name.eq_ignore_ascii_case("user-agent")
                            .then(|| value.trim().to_owned())
                    });
                    let request = Seen {
                        path: path.to_owned(),
                        query: query.to_owned(),
                        user_agent,
                        at,
                    };
                    let rank = {
                        let mut log = log.lock().unwrap();
                        log.push(request.clone());
                        log.len() - 1
                    };
                    let reply = handler(&request, rank);
                    tokio::time::sleep(reply.delay).await;
                    let retry = reply
                        .retry_after
                        .map(|v| format!("Retry-After: {v}\r\n"))
                        .unwrap_or_default();
                    let response = format!(
                        "HTTP/1.1 {} X\r\nContent-Type: application/json\r\n{retry}\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                        reply.status,
                        reply.body.len(),
                        reply.body
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self { addr, seen }
    }

    fn musicbrainz_url(&self) -> String {
        format!("http://{}/ws/2", self.addr)
    }

    fn cover_art_url(&self) -> String {
        format!("http://{}/caa", self.addr)
    }

    fn requests(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

/// Serves the recorded catalogue; any other path is a 404.
async fn catalogue() -> FakeServer {
    FakeServer::start(|req, _| match req.path.as_str() {
        "/ws/2/release" => Reply::mb("release_search.json"),
        "/ws/2/recording" => Reply::mb("recording_search.json"),
        p if p == format!("/ws/2/release/{DISCOVERY}") => Reply::mb("release_lookup.json"),
        p if p == format!("/caa/release/{DISCOVERY}") => Reply::caa("release.json"),
        p if p.starts_with("/caa/") => Reply::caa_not_found(),
        _ => Reply::mb_error(404, "error_404.json"),
    })
    .await
}

/// Fast retries and a short interval, so that tests that are not about timing stay quick.
const QUICK: Pacing = Pacing {
    min_interval: Duration::from_millis(5),
    retry_base: Duration::from_millis(40),
};

fn provider(server: &FakeServer, pacing: Pacing, settings: Settings) -> MusicBrainzProvider {
    MusicBrainzProvider::with_endpoints(
        &server.musicbrainz_url(),
        &server.cover_art_url(),
        pacing,
        SettingsView::fixed(settings),
    )
    .unwrap()
}

fn quick(server: &FakeServer) -> MusicBrainzProvider {
    provider(server, QUICK, Settings::default())
}

#[tokio::test]
async fn user_agent_carries_the_contact_from_the_settings() {
    let server = catalogue().await;
    let settings = Settings {
        musicbrainz_contact: "valentin@example.org".into(),
        ..Settings::default()
    };
    let mb = provider(&server, QUICK, settings);

    mb.search_releases("Daft Punk", "Discovery").await.unwrap();
    mb.cover_art(DISCOVERY, None).await.unwrap();

    let expected = format!(
        "OpenMosaik/{} ( valentin@example.org )",
        env!("CARGO_PKG_VERSION")
    );
    for request in server.requests() {
        assert_eq!(request.user_agent.as_deref(), Some(expected.as_str()));
    }
}

#[tokio::test]
async fn empty_contact_falls_back_to_the_project_url() {
    let server = catalogue().await;
    quick(&server)
        .search_releases("Daft Punk", "Discovery")
        .await
        .unwrap();
    let ua = server.requests()[0].user_agent.clone().unwrap();
    assert!(ua.starts_with("OpenMosaik/"), "{ua}");
    assert!(
        ua.ends_with("( https://github.com/Valtyyy/EpiKodi )"),
        "{ua}"
    );
}

#[tokio::test]
async fn musicbrainz_requests_are_at_least_a_second_apart_even_across_clones() {
    let server = catalogue().await;
    let mb = provider(&server, Pacing::default(), Settings::default());

    // Three concurrent callers sharing one provider: they must queue behind the limiter.
    let (a, b, c) = (mb.clone(), mb.clone(), mb.clone());
    let (r1, r2, r3) = tokio::join!(
        a.search_releases("Daft Punk", "Discovery"),
        b.search_recordings("Daft Punk", "One More Time"),
        c.release(DISCOVERY),
    );
    r1.unwrap();
    r2.unwrap();
    r3.unwrap();

    let mut times: Vec<Instant> = server.requests().iter().map(|r| r.at).collect();
    times.sort();
    assert_eq!(times.len(), 3);
    for pair in times.windows(2) {
        // A little slack: the gap is measured at the server, not at the client.
        assert!(
            pair[1] - pair[0] >= Duration::from_millis(900),
            "gap of {:?}",
            pair[1] - pair[0]
        );
    }
}

#[tokio::test]
async fn cover_art_archive_is_not_throttled() {
    let server = catalogue().await;
    let mb = provider(&server, Pacing::default(), Settings::default());
    let start = Instant::now();
    for _ in 0..3 {
        assert!(mb.cover_art(DISCOVERY, None).await.unwrap().is_some());
    }
    assert!(start.elapsed() < Duration::from_millis(900));
}

#[tokio::test]
async fn retries_a_503_with_a_growing_delay_then_succeeds() {
    let server = FakeServer::start(|_, rank| {
        if rank < 2 {
            Reply::mb_error(503, "error_503.json")
        } else {
            Reply::mb("release_search.json")
        }
    })
    .await;

    let found = quick(&server)
        .search_releases("Daft Punk", "Discovery")
        .await
        .unwrap();

    assert_eq!(found.len(), 2);
    let seen = server.requests();
    assert_eq!(seen.len(), 3);
    let (first_gap, second_gap) = (seen[1].at - seen[0].at, seen[2].at - seen[1].at);
    assert!(first_gap >= Duration::from_millis(35), "{first_gap:?}");
    assert!(second_gap >= Duration::from_millis(75), "{second_gap:?}");
}

#[tokio::test]
async fn gives_up_after_a_few_attempts_with_a_retryable_error() {
    let server = FakeServer::start(|_, _| Reply::mb_error(503, "error_503.json")).await;

    let err = quick(&server)
        .search_releases("Daft Punk", "Discovery")
        .await
        .unwrap_err();

    assert_eq!(
        err,
        MetadataError::RateLimited {
            retry_after_secs: None
        }
    );
    assert!(err.is_retryable());
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn retry_after_is_honored() {
    let server = FakeServer::start(|_, rank| {
        if rank == 0 {
            Reply::mb_error(429, "error_503.json").retry_after("1")
        } else {
            Reply::mb("release_search.json")
        }
    })
    .await;

    quick(&server)
        .search_releases("Daft Punk", "Discovery")
        .await
        .unwrap();

    let seen = server.requests();
    assert!(seen[1].at - seen[0].at >= Duration::from_millis(950));
}

#[tokio::test]
async fn a_very_long_retry_after_is_left_to_the_queue() {
    let server =
        FakeServer::start(|_, _| Reply::mb_error(503, "error_503.json").retry_after("120")).await;

    let err = quick(&server)
        .search_releases("Daft Punk", "Discovery")
        .await
        .unwrap_err();

    assert_eq!(
        err,
        MetadataError::RateLimited {
            retry_after_secs: Some(120)
        }
    );
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn definitive_errors_are_not_retried() {
    for (status, expected) in [
        (404, MetadataError::NotFound),
        (403, MetadataError::Malformed("HTTP 403".into())),
        (500, MetadataError::Server(500)),
    ] {
        let server = FakeServer::start(move |_, _| Reply::mb_error(status, "error_404.json")).await;
        let err = quick(&server).release(DISCOVERY).await.unwrap_err();
        assert_eq!(err, expected);
        assert_eq!(server.requests().len(), 1, "HTTP {status}");
    }
}

#[tokio::test]
async fn an_unparsable_body_is_malformed_and_final() {
    let server = FakeServer::start(|_, _| Reply::status(200, "<html>oops</html>".into())).await;
    let err = quick(&server)
        .search_releases("Daft Punk", "Discovery")
        .await
        .unwrap_err();
    assert!(matches!(err, MetadataError::Malformed(_)), "{err:?}");
    assert!(!err.is_retryable());
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn unreachable_server_is_a_retryable_error() {
    // A port nobody listens on: bind, note the address, close.
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead = closed.local_addr().unwrap();
    drop(closed);
    let mb = MusicBrainzProvider::with_endpoints(
        &format!("http://{dead}/ws/2"),
        &format!("http://{dead}/caa"),
        QUICK,
        SettingsView::fixed(Settings::default()),
    )
    .unwrap();

    let start = Instant::now();
    let err = mb
        .search_releases("Daft Punk", "Discovery")
        .await
        .unwrap_err();
    assert!(matches!(err, MetadataError::Unreachable(_)), "{err:?}");
    assert!(err.is_retryable());
    // Two waits of 40 and 80 ms between the three attempts.
    assert!(start.elapsed() >= Duration::from_millis(110));
}

#[tokio::test]
async fn timeout_follows_network_timeout_ms() {
    let server = FakeServer::start(|_, _| {
        Reply::mb("release_search.json").after(Duration::from_millis(600))
    })
    .await;
    let settings = Settings {
        network_timeout_ms: 100,
        ..Settings::default()
    };
    let start = Instant::now();
    let err = provider(&server, QUICK, settings)
        .search_releases("Daft Punk", "Discovery")
        .await
        .unwrap_err();
    assert!(matches!(err, MetadataError::Unreachable(_)), "{err:?}");
    // Each attempt is cut at 100 ms, not left to wait for the 600 ms answer.
    assert!(start.elapsed() < Duration::from_millis(1500));
}

#[tokio::test]
async fn release_search_parses_ids_names_and_year() {
    let server = catalogue().await;
    let found = quick(&server)
        .search_releases("Daft Punk", "Discovery")
        .await
        .unwrap();

    assert_eq!(found.len(), 2);
    let first = &found[0];
    assert_eq!(first.release_id, DISCOVERY);
    assert_eq!(first.release_group_id.as_deref(), Some(DISCOVERY_GROUP));
    assert_eq!(first.title, "Discovery");
    assert_eq!(first.artist.id, DAFT_PUNK);
    assert_eq!(first.artist.name, "Daft Punk");
    assert_eq!(first.artist_credit, "Daft Punk");
    assert_eq!(first.date.as_deref(), Some("2001-03-12"));
    assert_eq!(first.year, Some(2001));
    assert_eq!(first.track_count, Some(14));
    assert_eq!(first.score, 100);

    // A credit in another script still resolves to the canonical artist.
    let second = &found[1];
    assert_eq!(second.artist.name, "Daft Punk");
    assert_eq!(second.artist_credit, "ダフト・パンク");
    assert_eq!(second.date.as_deref(), Some("2001"));
    assert_eq!(second.year, Some(2001));
    assert_eq!(second.score, 87);

    let request = &server.requests()[0];
    assert_eq!(request.path, "/ws/2/release");
    assert_eq!(
        request.param("query").as_deref(),
        Some(r#"artist:"Daft Punk" AND release:"Discovery""#)
    );
    assert_eq!(request.param("fmt").as_deref(), Some("json"));
    assert_eq!(request.param("limit").as_deref(), Some("10"));
}

#[tokio::test]
async fn search_terms_are_escaped_and_blank_terms_skip_the_request() {
    let server = catalogue().await;
    let mb = quick(&server);

    mb.search_releases(r#"Guns "N" Roses"#, r"Use Your Illusion \ I")
        .await
        .unwrap();
    assert_eq!(
        server.requests()[0].param("query").as_deref(),
        Some(r#"artist:"Guns \"N\" Roses" AND release:"Use Your Illusion \\ I""#)
    );

    // Compilation: no artist, the title alone is searched.
    mb.search_releases("  ", "Now 42").await.unwrap();
    assert_eq!(
        server.requests()[1].param("query").as_deref(),
        Some(r#"release:"Now 42""#)
    );

    assert!(
        mb.search_releases("Daft Punk", " ")
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        mb.search_recordings("Daft Punk", "")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn recording_search_parses_credit_year_and_release() {
    let server = catalogue().await;
    let found = quick(&server)
        .search_recordings("Daft Punk", "One More Time")
        .await
        .unwrap();

    assert_eq!(found.len(), 1);
    let rec = &found[0];
    assert_eq!(rec.recording_id, "22222222-aaaa-4bbb-8ccc-000000000001");
    assert_eq!(rec.title, "One More Time");
    assert_eq!(rec.artist.id, DAFT_PUNK);
    assert_eq!(rec.artist.name, "Daft Punk");
    assert_eq!(rec.artist_credit, "Daft Punk feat. Romanthony");
    assert_eq!(rec.duration_ms, Some(320_357));
    // First release listed, but the year is the earliest one.
    assert_eq!(
        rec.release_id.as_deref(),
        Some("5c5c5c5c-1111-4222-8333-444444444444")
    );
    assert_eq!(rec.release_title.as_deref(), Some("One More Time (single)"));
    assert_eq!(rec.year, Some(2000));
    assert_eq!(rec.score, 100);

    let query = server.requests()[0].param("query").unwrap();
    assert_eq!(query, r#"artist:"Daft Punk" AND recording:"One More Time""#);
}

#[tokio::test]
async fn release_lookup_gives_an_ordered_track_list() {
    let server = catalogue().await;
    let release = quick(&server).release(DISCOVERY).await.unwrap();

    assert_eq!(release.release_id, DISCOVERY);
    assert_eq!(release.release_group_id.as_deref(), Some(DISCOVERY_GROUP));
    assert_eq!(release.artist.name, "Daft Punk");
    assert_eq!(release.year, Some(2001));
    let titles: Vec<&str> = release.tracks.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["One More Time", "Aerodynamic", "Digital Love"]);
    assert_eq!(release.tracks[0].disc, 1);
    assert_eq!(release.tracks[0].number, 1);
    assert_eq!(release.tracks[0].duration_ms, Some(320_357));
    assert_eq!(
        release.tracks[0].recording_id.as_deref(),
        Some("22222222-aaaa-4bbb-8ccc-000000000001")
    );
    // `length: null` and a missing `length` are both unknown.
    assert_eq!(release.tracks[1].duration_ms, None);

    let request = &server.requests()[0];
    assert_eq!(request.path, format!("/ws/2/release/{DISCOVERY}"));
    assert_eq!(
        request.param("inc").as_deref(),
        Some("recordings artist-credits release-groups")
    );
}

#[tokio::test]
async fn unknown_release_is_not_found_and_bad_ids_never_reach_the_network() {
    let server = catalogue().await;
    let mb = quick(&server);

    assert_eq!(
        mb.release("00000000-0000-4000-8000-000000000000").await,
        Err(MetadataError::NotFound)
    );
    let before = server.requests().len();
    assert!(matches!(
        mb.release("../../etc/passwd").await,
        Err(MetadataError::Malformed(_))
    ));
    assert!(matches!(
        mb.cover_art(DISCOVERY, Some("nope")).await,
        Err(MetadataError::Malformed(_))
    ));
    assert_eq!(server.requests().len(), before);
}

#[tokio::test]
async fn cover_art_picks_the_front_image_and_upgrades_to_https() {
    let server = catalogue().await;
    let cover = quick(&server)
        .cover_art(DISCOVERY, Some(DISCOVERY_GROUP))
        .await
        .unwrap()
        .expect("a cover");

    assert_eq!(
        cover.front_url,
        format!("https://coverartarchive.org/release/{DISCOVERY}/7010000001.jpg")
    );
    assert_eq!(
        cover.thumbnail_url.as_deref(),
        Some(
            format!("https://coverartarchive.org/release/{DISCOVERY}/7010000001-500.jpg").as_str()
        )
    );
    // The release had a cover: the group is not asked.
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn no_cover_is_none_not_an_error() {
    let server = FakeServer::start(|_, _| Reply::caa_not_found()).await;
    let mb = quick(&server);

    assert_eq!(mb.cover_art(DISCOVERY, None).await, Ok(None));
    assert_eq!(
        mb.cover_art(DISCOVERY, Some(DISCOVERY_GROUP)).await,
        Ok(None)
    );
    // A 404 is final: one request per scope, no retry.
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn cover_falls_back_to_the_release_group() {
    let server = FakeServer::start(|req, _| {
        if req.path == format!("/caa/release-group/{DISCOVERY_GROUP}") {
            Reply::caa("release_group.json")
        } else {
            Reply::caa_not_found()
        }
    })
    .await;

    let cover = quick(&server)
        .cover_art(DISCOVERY, Some(DISCOVERY_GROUP))
        .await
        .unwrap()
        .expect("the group cover");

    assert!(cover.front_url.ends_with("/7010000001.jpg"));
    // No 500 px thumbnail in this fixture: the archive's "large" alias is used.
    assert!(cover.thumbnail_url.unwrap().ends_with("-500.jpg"));
    let paths: Vec<String> = server.requests().into_iter().map(|r| r.path).collect();
    assert_eq!(
        paths,
        [
            format!("/caa/release/{DISCOVERY}"),
            format!("/caa/release-group/{DISCOVERY_GROUP}")
        ]
    );
}

#[tokio::test]
async fn cover_archive_outage_is_retried_without_the_musicbrainz_limiter() {
    let server = FakeServer::start(|_, rank| {
        if rank == 0 {
            Reply::status(503, String::new())
        } else {
            Reply::caa("release.json")
        }
    })
    .await;
    let cover = quick(&server).cover_art(DISCOVERY, None).await.unwrap();
    assert!(cover.is_some());
    assert_eq!(server.requests().len(), 2);
}
