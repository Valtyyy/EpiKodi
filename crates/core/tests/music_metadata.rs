//! The in-memory `MusicMetadataProvider` and its error contract shared with TMDB.

use om_core::testing::MemoryMusicMetadataProvider;
use om_core::{
    ArtistRef, CoverArt, MetadataError, MusicMetadataProvider, ReleaseDetails, ReleaseMatch,
};

fn artist() -> ArtistRef {
    ArtistRef {
        id: "056e4f3e-d505-4dad-8ec1-d04f521cbb56".into(),
        name: "Daft Punk".into(),
    }
}

fn discovery() -> (ReleaseMatch, ReleaseDetails) {
    (
        ReleaseMatch {
            release_id: "rel".into(),
            release_group_id: Some("grp".into()),
            title: "Discovery".into(),
            artist: artist(),
            artist_credit: "Daft Punk".into(),
            date: Some("2001-03-12".into()),
            year: Some(2001),
            track_count: Some(14),
            score: 100,
        },
        ReleaseDetails {
            release_id: "rel".into(),
            release_group_id: Some("grp".into()),
            title: "Discovery".into(),
            artist: artist(),
            artist_credit: "Daft Punk".into(),
            date: Some("2001-03-12".into()),
            year: Some(2001),
            tracks: Vec::new(),
        },
    )
}

fn cover(name: &str) -> CoverArt {
    CoverArt {
        front_url: format!("https://example.org/{name}.jpg"),
        thumbnail_url: None,
    }
}

#[tokio::test]
async fn fake_searches_ignoring_case_serves_details_and_fails_on_demand() {
    let fake = MemoryMusicMetadataProvider::default();
    let (found, details) = discovery();
    fake.add_release(found, details);

    let hits = fake
        .search_releases(" daft punk ", "DISCOVERY")
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert!(
        fake.search_releases("Daft Punk", "Homework")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(fake.release("rel").await.unwrap().title, "Discovery");
    assert_eq!(fake.release("nope").await, Err(MetadataError::NotFound));

    fake.fail_with(MetadataError::RateLimited {
        retry_after_secs: Some(5),
    });
    let err = fake.release("rel").await.unwrap_err();
    assert!(err.is_retryable());
    fake.succeed();
    assert!(fake.release("rel").await.is_ok());
    assert_eq!(fake.calls().len(), 6);
}

#[tokio::test]
async fn fake_cover_falls_back_to_the_release_group_and_may_be_absent() {
    let fake = MemoryMusicMetadataProvider::default();
    assert_eq!(fake.cover_art("rel", Some("grp")).await, Ok(None));

    fake.add_cover("grp", cover("group"));
    assert_eq!(
        fake.cover_art("rel", Some("grp")).await,
        Ok(Some(cover("group")))
    );
    assert_eq!(fake.cover_art("rel", None).await, Ok(None));

    fake.add_cover("rel", cover("release"));
    assert_eq!(
        fake.cover_art("rel", Some("grp")).await,
        Ok(Some(cover("release")))
    );
}

#[test]
fn provider_neutral_messages_do_not_name_tmdb() {
    for error in [
        MetadataError::Unreachable("délai dépassé".into()),
        MetadataError::RateLimited {
            retry_after_secs: None,
        },
        MetadataError::Server(503),
        MetadataError::Malformed("x".into()),
    ] {
        assert!(!error.to_string().contains("TMDB"), "{error}");
    }
}
