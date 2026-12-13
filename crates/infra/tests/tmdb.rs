//! `TmdbProvider` against recorded TMDB responses served by a local server.
//! Nothing here leaves 127.0.0.1 (hard rule 8).

use std::sync::{Arc, Mutex};

use infra::TmdbProvider;
use om_core::testing::{MemoryEnvironment, MemorySecretStore};
use om_core::{
    MetadataError, MetadataProvider, SecretKey, SecretStore, SecretValue, Settings, SettingsView,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const API_KEY: &str = "0123456789abcdef0123456789abcdef";
const READ_TOKEN: &str = "eyJhbGciOiJIUzI1NiJ9.eyJhdWQiOiJ4In0.c2lnbmF0dXJl";

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/tmdb/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

struct Reply {
    status: u16,
    body: String,
    retry_after: Option<&'static str>,
}

impl Reply {
    fn ok(fixture_name: &str) -> Self {
        Self::status(200, fixture_name)
    }

    fn status(status: u16, fixture_name: &str) -> Self {
        Self {
            status,
            body: fixture(fixture_name),
            retry_after: None,
        }
    }
}

#[derive(Debug, Clone)]
struct Seen {
    target: String,
    authorization: Option<String>,
}

type Handler = dyn Fn(&str) -> Reply + Send + Sync;

struct FakeTmdb {
    base_url: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl FakeTmdb {
    /// `handler` receives the path without its query string.
    async fn start(handler: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}/3", listener.local_addr().unwrap());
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
                    let head = String::from_utf8_lossy(&buf).into_owned();
                    let target = head
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or_default()
                        .to_owned();
                    let authorization = head.lines().find_map(|l| {
                        let (name, value) = l.split_once(':')?;
                        name.eq_ignore_ascii_case("authorization")
                            .then(|| value.trim().to_owned())
                    });
                    let path = target.split('?').next().unwrap_or_default().to_owned();
                    log.lock().unwrap().push(Seen {
                        target,
                        authorization,
                    });
                    let reply = handler(path.trim_start_matches("/3"));
                    let retry = reply
                        .retry_after
                        .map(|v| format!("Retry-After: {v}\r\n"))
                        .unwrap_or_default();
                    let response = format!(
                        "HTTP/1.1 {} X\r\nContent-Type: application/json;charset=utf-8\r\n{retry}\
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
        Self { base_url, seen }
    }

    fn requests(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

/// Serves the recorded catalogue; any other path is a 404.
async fn catalogue() -> FakeTmdb {
    FakeTmdb::start(|path| match path {
        "/search/movie" => Reply::ok("search_movie.json"),
        "/search/tv" => Reply::ok("search_tv.json"),
        "/movie/27205" => Reply::ok("movie_details.json"),
        "/tv/1399" => Reply::ok("tv_details.json"),
        "/tv/1399/season/1" => Reply::ok("season.json"),
        "/authentication" => Reply::ok("authentication.json"),
        _ => Reply::status(404, "error_404.json"),
    })
    .await
}

struct Harness {
    provider: TmdbProvider,
    store: Arc<MemorySecretStore>,
}

async fn harness(base_url: &str, key: Option<&str>) -> Harness {
    harness_with(base_url, key, &[], Settings::default()).await
}

async fn harness_with(
    base_url: &str,
    key: Option<&str>,
    env: &[(&str, &str)],
    settings: Settings,
) -> Harness {
    let store = Arc::new(MemorySecretStore::default());
    if let Some(key) = key {
        store
            .set(SecretKey::TmdbApiKey, SecretValue::new(key))
            .await
            .unwrap();
    }
    let provider = TmdbProvider::with_base_url(
        base_url,
        store.clone(),
        Arc::new(MemoryEnvironment::with(env)),
        SettingsView::fixed(settings),
    )
    .unwrap();
    Harness { provider, store }
}

#[tokio::test]
async fn without_key_the_provider_is_disabled_and_makes_no_request() {
    let server = catalogue().await;
    let h = harness(&server.base_url, None).await;

    assert_eq!(
        h.provider.search_movies("Inception", None).await,
        Err(MetadataError::Disabled)
    );
    assert_eq!(h.provider.movie(27205).await, Err(MetadataError::Disabled));
    assert_eq!(h.provider.check(None).await, Err(MetadataError::Disabled));
    assert!(server.requests().is_empty());

    let message = MetadataError::Disabled.to_string();
    assert!(message.contains("clé TMDB"), "{message}");
    let app: om_core::AppError = MetadataError::Disabled.into();
    assert_eq!(app.code, "metadata_disabled");
    assert!(!MetadataError::Disabled.is_retryable());
}

#[tokio::test]
async fn a_key_saved_later_is_used_without_restart() {
    let server = catalogue().await;
    let h = harness(&server.base_url, None).await;
    assert_eq!(h.provider.check(None).await, Err(MetadataError::Disabled));

    h.store
        .set(SecretKey::TmdbApiKey, SecretValue::new(API_KEY))
        .await
        .unwrap();
    assert_eq!(h.provider.check(None).await, Ok(()));
}

#[tokio::test]
async fn environment_key_wins_over_the_keyring() {
    let server = catalogue().await;
    let h = harness_with(
        &server.base_url,
        Some(API_KEY),
        &[(
            "OPEN_MOSAIK_TMDB_API_KEY",
            "fedcba9876543210fedcba9876543210",
        )],
        Settings::default(),
    )
    .await;
    h.provider.check(None).await.unwrap();
    let seen = server.requests();
    assert!(
        seen[0]
            .target
            .contains("api_key=fedcba9876543210fedcba9876543210")
    );
}

#[tokio::test]
async fn rejected_key_is_invalid_key_and_not_retryable() {
    let server = FakeTmdb::start(|_| Reply::status(401, "error_401.json")).await;
    let h = harness(&server.base_url, Some("wrong")).await;

    let err = h
        .provider
        .search_movies("Inception", None)
        .await
        .unwrap_err();
    assert_eq!(err, MetadataError::InvalidKey);
    assert!(!err.is_retryable());
    assert_eq!(h.provider.check(None).await, Err(MetadataError::InvalidKey));
}

#[tokio::test]
async fn check_validates_a_candidate_key_without_storing_it() {
    let server = FakeTmdb::start(|_| Reply::status(401, "error_401.json")).await;
    let h = harness(&server.base_url, None).await;
    let candidate = SecretValue::new("candidate-key");

    assert_eq!(
        h.provider.check(Some(&candidate)).await,
        Err(MetadataError::InvalidKey)
    );
    assert!(!h.store.status(SecretKey::TmdbApiKey).await.unwrap());

    let ok = catalogue().await;
    let h = harness(&ok.base_url, None).await;
    assert_eq!(h.provider.check(Some(&candidate)).await, Ok(()));
    assert!(ok.requests()[0].target.starts_with("/3/authentication?"));
}

#[tokio::test]
async fn movie_search_parses_hits_and_passes_language_region_and_year() {
    let server = catalogue().await;
    let h = harness(&server.base_url, Some(API_KEY)).await;

    let hits = h
        .provider
        .search_movies("Inception", Some(2010))
        .await
        .unwrap();

    assert_eq!(hits.len(), 2);
    let first = &hits[0];
    assert_eq!(first.id, 27205);
    assert_eq!(first.title, "Inception");
    assert_eq!(first.year, Some(2010));
    assert_eq!(
        first.poster_url.as_deref(),
        Some("https://image.tmdb.org/t/p/w500/xlaY2zyzMfkhk0HSC5VUwzoZPU1.jpg")
    );
    // Empty strings and nulls from TMDB become `None`.
    let second = &hits[1];
    assert_eq!(second.year, None);
    assert_eq!(second.overview, None);
    assert_eq!(second.poster_url, None);

    let target = &server.requests()[0].target;
    for expected in [
        "/3/search/movie?",
        "query=Inception",
        "year=2010",
        "language=fr-FR",
        "region=FR",
        "include_adult=false",
        &format!("api_key={API_KEY}"),
    ] {
        assert!(
            target.contains(expected),
            "{expected} missing from {target}"
        );
    }
}

#[tokio::test]
async fn language_and_region_follow_the_settings() {
    let server = catalogue().await;
    let settings = Settings {
        metadata_language: "en-US".into(),
        metadata_region: "US".into(),
        ..Settings::default()
    };
    let h = harness_with(&server.base_url, Some(API_KEY), &[], settings).await;

    h.provider.search_movies("Inception", None).await.unwrap();
    h.provider.movie(27205).await.unwrap();

    let seen = server.requests();
    assert!(seen[0].target.contains("language=en-US"));
    assert!(seen[0].target.contains("region=US"));
    assert!(seen[1].target.contains("language=en-US"));
}

#[tokio::test]
async fn titles_are_url_encoded() {
    let server = catalogue().await;
    let h = harness(&server.base_url, Some(API_KEY)).await;
    h.provider.search_movies("Amélie & Co", None).await.unwrap();
    let target = &server.requests()[0].target;
    assert!(target.contains("query=Am%C3%A9lie+%26+Co"), "{target}");
}

#[tokio::test]
async fn movie_details_carry_cast_genres_and_images() {
    let server = catalogue().await;
    let h = harness(&server.base_url, Some(API_KEY)).await;

    let movie = h.provider.movie(27205).await.unwrap();

    assert_eq!(movie.title, "Inception");
    assert_eq!(movie.release_date.as_deref(), Some("2010-07-15"));
    assert_eq!(movie.year, Some(2010));
    assert_eq!(movie.runtime_minutes, Some(148));
    assert_eq!(movie.vote_average, Some(8.369));
    let genres: Vec<_> = movie
        .genres
        .iter()
        .map(|g| (g.id, g.name.as_str()))
        .collect();
    assert_eq!(
        genres,
        [(28, "Action"), (878, "Science-Fiction"), (12, "Aventure")]
    );
    assert_eq!(
        movie.backdrop_url.as_deref(),
        Some("https://image.tmdb.org/t/p/w1280/8ZTVqvKDQ8emSGUEMjsS4yHAwrp.jpg")
    );
    assert_eq!(movie.cast.len(), 3);
    let lead = &movie.cast[0];
    assert_eq!(
        (
            lead.person_id,
            lead.name.as_str(),
            lead.character.as_deref(),
            lead.order
        ),
        (6193, "Leonardo DiCaprio", Some("Cobb"), 0)
    );
    assert_eq!(
        lead.profile_url.as_deref(),
        Some("https://image.tmdb.org/t/p/w185/wo2hJpn04vbtmh0B9utCFdsQhxM.jpg")
    );
    let last = &movie.cast[2];
    assert_eq!(
        (last.character.as_deref(), last.profile_url.as_deref()),
        (None, None)
    );

    assert!(
        server.requests()[0]
            .target
            .contains("append_to_response=credits")
    );
}

#[tokio::test]
async fn series_search_details_and_season() {
    let server = catalogue().await;
    let h = harness(&server.base_url, Some(API_KEY)).await;

    let hits = h
        .provider
        .search_series("Game of Thrones", Some(2011))
        .await
        .unwrap();
    assert_eq!(hits[0].id, 1399);
    assert_eq!(hits[0].first_air_year, Some(2011));
    assert!(
        server.requests()[0]
            .target
            .contains("first_air_date_year=2011")
    );

    let series = h.provider.series(1399).await.unwrap();
    assert_eq!(series.name, "Game of Thrones");
    assert_eq!(series.genres.len(), 2);
    assert_eq!(series.seasons.len(), 2);
    assert_eq!(series.seasons[1].number, 1);
    assert_eq!(series.seasons[1].episode_count, 10);
    assert_eq!(series.seasons[0].poster_url, None);
    // Sorted by billing order whatever the payload order.
    let cast: Vec<_> = series.cast.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(cast, ["Kit Harington", "Peter Dinklage"]);

    let season = h.provider.season(1399, 1).await.unwrap();
    assert_eq!((season.series_id, season.number), (1399, 1));
    assert_eq!(season.episodes.len(), 2);
    assert_eq!(season.episodes[0].name, "L'Hiver vient");
    assert_eq!(season.episodes[0].runtime_minutes, Some(62));
    assert_eq!(season.episodes[1].runtime_minutes, None);
    assert_eq!(season.episodes[1].still_url, None);
}

#[tokio::test]
async fn unknown_id_is_not_found() {
    let server = catalogue().await;
    let h = harness(&server.base_url, Some(API_KEY)).await;
    let err = h.provider.movie(1).await.unwrap_err();
    assert_eq!(err, MetadataError::NotFound);
    assert!(!err.is_retryable());
}

#[tokio::test]
async fn read_access_token_goes_in_the_authorization_header_not_the_url() {
    let server = catalogue().await;
    let h = harness(&server.base_url, Some(READ_TOKEN)).await;

    h.provider.search_movies("Inception", None).await.unwrap();

    let seen = &server.requests()[0];
    assert_eq!(
        seen.authorization.as_deref(),
        Some(&*format!("Bearer {READ_TOKEN}"))
    );
    assert!(!seen.target.contains("api_key"));
    assert!(!seen.target.contains(READ_TOKEN));
}

#[tokio::test]
async fn rate_limit_and_server_errors_are_retryable_and_distinct() {
    let server = FakeTmdb::start(|path| match path {
        "/movie/1" => Reply {
            status: 429,
            body: "{}".into(),
            retry_after: Some("7"),
        },
        _ => Reply {
            status: 503,
            body: "{}".into(),
            retry_after: None,
        },
    })
    .await;
    let h = harness(&server.base_url, Some(API_KEY)).await;

    let limited = h.provider.movie(1).await.unwrap_err();
    assert_eq!(
        limited,
        MetadataError::RateLimited {
            retry_after_secs: Some(7)
        }
    );
    assert!(limited.is_retryable());

    let down = h.provider.movie(2).await.unwrap_err();
    assert_eq!(down, MetadataError::Server(503));
    assert!(down.is_retryable());
}

#[tokio::test]
async fn unreadable_body_is_malformed_and_not_retryable() {
    let server = FakeTmdb::start(|_| Reply {
        status: 200,
        body: "<html>captive portal</html>".into(),
        retry_after: None,
    })
    .await;
    let h = harness(&server.base_url, Some(API_KEY)).await;
    let err = h.provider.movie(1).await.unwrap_err();
    assert!(matches!(err, MetadataError::Malformed(_)), "{err:?}");
    assert!(!err.is_retryable());
}

#[tokio::test]
async fn unreachable_server_is_a_retryable_network_error_without_the_key() {
    // Bind then drop: the port is free again, so the connection is refused.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/3", listener.local_addr().unwrap());
    drop(listener);
    let h = harness(&base_url, Some(API_KEY)).await;

    let err = h
        .provider
        .search_movies("Inception", None)
        .await
        .unwrap_err();

    assert!(matches!(err, MetadataError::Unreachable(_)), "{err:?}");
    assert!(err.is_retryable());
    let shown = format!("{err} {err:?} {:?}", om_core::AppError::from(err.clone()));
    assert!(!shown.contains(API_KEY), "key leaked: {shown}");
}

#[tokio::test]
async fn timeout_comes_from_the_network_setting() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/3", listener.local_addr().unwrap());
    // Accepts the connection and never answers.
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });
    let settings = Settings {
        network_timeout_ms: 150,
        ..Settings::default()
    };
    let h = harness_with(&base_url, Some(API_KEY), &[], settings).await;

    let started = std::time::Instant::now();
    let err = h.provider.movie(27205).await.unwrap_err();

    assert_eq!(err, MetadataError::Unreachable("délai dépassé".into()));
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}
