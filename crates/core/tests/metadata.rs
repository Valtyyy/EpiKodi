//! The metadata error contract and the in-memory fake used by later service tests.

use om_core::testing::MemoryMetadataProvider;
use om_core::{
    AppError, MetadataError, MetadataProvider, MovieDetails, MovieSummary, SecretError, SecretValue,
};

fn dune() -> (MovieSummary, MovieDetails) {
    (
        MovieSummary {
            id: 438631,
            title: "Dune".into(),
            original_title: "Dune".into(),
            year: Some(2021),
            overview: None,
            poster_url: None,
            popularity: 1.0,
        },
        MovieDetails {
            id: 438631,
            title: "Dune".into(),
            original_title: "Dune".into(),
            overview: None,
            release_date: Some("2021-09-15".into()),
            year: Some(2021),
            runtime_minutes: Some(155),
            genres: Vec::new(),
            poster_url: None,
            backdrop_url: None,
            vote_average: None,
            cast: Vec::new(),
        },
    )
}

#[test]
fn only_transient_errors_are_retryable() {
    let retryable = [
        MetadataError::Unreachable("délai dépassé".into()),
        MetadataError::RateLimited {
            retry_after_secs: None,
        },
        MetadataError::Server(502),
        MetadataError::Secret(SecretError::Locked),
    ];
    let final_ = [
        MetadataError::Disabled,
        MetadataError::InvalidKey,
        MetadataError::NotFound,
        MetadataError::Malformed("x".into()),
    ];
    assert!(retryable.iter().all(MetadataError::is_retryable));
    assert!(final_.iter().all(|e| !e.is_retryable()));
}

#[test]
fn disabled_maps_to_an_app_error_with_a_french_hint() {
    let app = AppError::from(MetadataError::Disabled);
    assert_eq!(app.code, "metadata_disabled");
    assert!(app.message.contains("clé TMDB"));
    assert!(app.suggestion.is_some());
}

#[tokio::test]
async fn fake_searches_serves_details_and_fails_on_demand() {
    let fake = MemoryMetadataProvider::default();
    let (summary, details) = dune();
    fake.add_movie(summary, details);

    assert_eq!(
        fake.search_movies("dun", Some(2021)).await.unwrap().len(),
        1
    );
    assert!(
        fake.search_movies("dun", Some(1984))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(fake.movie(438631).await.unwrap().runtime_minutes, Some(155));
    assert_eq!(fake.movie(1).await, Err(MetadataError::NotFound));

    fake.fail_with(MetadataError::Unreachable("hors ligne".into()));
    assert!(fake.movie(438631).await.unwrap_err().is_retryable());
    fake.succeed();
    assert!(fake.movie(438631).await.is_ok());
    assert_eq!(
        fake.calls().first().unwrap(),
        "search_movies:dun:Some(2021)"
    );
}

#[tokio::test]
async fn fake_check_rejects_missing_and_unknown_keys() {
    let fake = MemoryMetadataProvider::default();
    fake.accept_only_key("good");
    assert_eq!(fake.check(None).await, Err(MetadataError::Disabled));
    assert_eq!(
        fake.check(Some(&SecretValue::new("bad"))).await,
        Err(MetadataError::InvalidKey)
    );
    assert_eq!(fake.check(Some(&SecretValue::new("good"))).await, Ok(()));
}

#[tokio::test]
async fn fake_check_without_candidate_validates_the_configured_key() {
    let fake = MemoryMetadataProvider::default();
    fake.accept_only_key("good");
    fake.configure_key(Some("good"));
    assert_eq!(fake.check(None).await, Ok(()));
    fake.configure_key(Some("bad"));
    assert_eq!(fake.check(None).await, Err(MetadataError::InvalidKey));
    fake.configure_key(None);
    assert_eq!(fake.check(None).await, Err(MetadataError::Disabled));
}

#[tokio::test]
async fn fake_search_with_a_blank_title_finds_nothing() {
    let fake = MemoryMetadataProvider::default();
    let (summary, details) = dune();
    fake.add_movie(summary, details);
    assert!(fake.search_movies("  ", None).await.unwrap().is_empty());
}
