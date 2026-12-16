//! Behaviour every [`Repositories`] implementation must have. The in-memory
//! fakes and the SQLite repositories run the same cases, so a service tested
//! against the fakes behaves the same in production.
//!
//! Use [`crate::repository_contract_tests!`] with an `async fn(Arc<ManualClock>) -> Repositories`
//! that returns a fresh, empty set on each call.

mod catalog;
mod library;

use std::sync::Arc;

use serde_json::json;

pub use catalog::{
    album_detail_orders_tracks_and_puts_untagged_last,
    album_pages_do_not_overlap_and_report_the_total,
    albums_are_listed_with_counts_cover_and_artist,
    albums_are_sorted_by_year_with_unknown_years_last, an_empty_library_has_no_music,
    an_empty_library_has_no_series, an_empty_library_lists_nothing,
    artist_pages_do_not_overlap_and_report_the_total, artists_are_sorted_with_counts_and_a_cover,
    episodes_are_ordered_with_their_progress, movie_pages_do_not_overlap_and_report_the_total,
    movie_rows_carry_year_poster_and_flags, movies_are_filtered_by_review,
    movies_are_sorted_with_stable_ties, movies_in_progress_are_listed_by_last_play,
    series_are_sorted_with_stable_ties, series_detail_lists_seasons_and_the_episode_to_resume,
    series_pages_do_not_overlap_and_report_the_total, series_rows_carry_counts_poster_and_review,
};
pub use library::{
    applied_metadata_is_read_back_and_locks_are_respected,
    attach_creates_works_with_their_parents_and_jobs,
    attach_reuses_works_by_key_and_leaves_locked_ones, candidates_are_kept_per_provider,
    series_episodes_and_albums_are_enriched, the_queue_claims_due_jobs_and_records_outcomes,
};

use super::ManualClock;
use crate::repository::{CONFLICT, NOT_FOUND};
use crate::{
    AppError, AudioTags, ExtensionStatus, MediaKind, NewDevice, NewExtension, NewMediaFile,
    NewMediaItem, NewSource, Repositories, SourceKind, SourceUpdate,
};

/// Expands to one `#[tokio::test]` per contract case. The calling crate needs
/// `tokio` with the `macros` and `rt` features in its dev-dependencies.
#[macro_export]
macro_rules! repository_contract_tests {
    ($factory:path) => {
        $crate::repository_contract_tests!(@cases $factory;
            source_crud,
            source_insert_conflicts_and_unknown_extension,
            source_generation_and_scan_stamp,
            source_operations_on_unknown_id_are_not_found,
            upsert_keeps_id_and_link_and_clears_missing,
            upsert_is_atomic_and_needs_a_source,
            mark_missing_only_stamps_given_present_files,
            purge_removes_old_missing_files_but_keeps_works_and_progress,
            audio_tags_follow_the_version_of_their_file,
            deleting_a_source_removes_its_files,
            items_insert_get_and_link,
            item_files_are_listed_by_source_then_path,
            progress_save_get_clear,
            devices_lifecycle,
            devices_reject_duplicate_id_or_token,
            extensions_lifecycle_and_cascade,
            attach_creates_works_with_their_parents_and_jobs,
            attach_reuses_works_by_key_and_leaves_locked_ones,
            applied_metadata_is_read_back_and_locks_are_respected,
            series_episodes_and_albums_are_enriched,
            candidates_are_kept_per_provider,
            the_queue_claims_due_jobs_and_records_outcomes,
            movies_are_sorted_with_stable_ties,
            movies_are_filtered_by_review,
            movie_pages_do_not_overlap_and_report_the_total,
            movie_rows_carry_year_poster_and_flags,
            movies_in_progress_are_listed_by_last_play,
            an_empty_library_lists_nothing,
            series_are_sorted_with_stable_ties,
            series_rows_carry_counts_poster_and_review,
            series_pages_do_not_overlap_and_report_the_total,
            series_detail_lists_seasons_and_the_episode_to_resume,
            episodes_are_ordered_with_their_progress,
            an_empty_library_has_no_series,
            artists_are_sorted_with_counts_and_a_cover,
            artist_pages_do_not_overlap_and_report_the_total,
            albums_are_listed_with_counts_cover_and_artist,
            albums_are_sorted_by_year_with_unknown_years_last,
            album_pages_do_not_overlap_and_report_the_total,
            album_detail_orders_tracks_and_puts_untagged_last,
            an_empty_library_has_no_music,
        );
    };
    (@cases $factory:path; $($case:ident),* $(,)?) => {
        $(
            #[tokio::test]
            async fn $case() {
                $crate::testing::contract::$case($factory).await;
            }
        )*
    };
}

const START_MS: u64 = 1_000;

fn assert_code<T: std::fmt::Debug>(result: Result<T, AppError>, code: &str) {
    match result {
        Err(e) => assert_eq!(e.code, code, "unexpected error {e:?}"),
        Ok(v) => panic!("expected a {code} error, got {v:?}"),
    }
}

async fn setup<F, Fut>(make: F) -> (Repositories, Arc<ManualClock>)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let clock = Arc::new(ManualClock::new(START_MS));
    (make(clock.clone()).await, clock)
}

fn local(id: &str, name: &str) -> NewSource {
    NewSource {
        id: id.into(),
        kind: SourceKind::Local,
        name: name.into(),
        location: format!("/srv/{id}"),
        credential_ref: None,
    }
}

fn file(id: &str, rel_path: &str, size: u64) -> NewMediaFile {
    NewMediaFile {
        id: id.into(),
        rel_path: rel_path.into(),
        size,
        mtime_ms: 10,
        audio_tags: None,
    }
}

fn ids<const N: usize>(ids: [&str; N]) -> Vec<String> {
    ids.map(String::from).to_vec()
}

fn movie(id: &str) -> NewMediaItem {
    NewMediaItem {
        id: id.into(),
        kind: MediaKind::Movie,
        title: "Le Voyage".into(),
        sort_title: "voyage".into(),
        duration_ms: Some(5_400_000),
    }
}

fn extension(id: &str, version: &str) -> NewExtension {
    NewExtension {
        id: id.into(),
        name: "Films libres".into(),
        version: version.into(),
        enabled: true,
        granted_permissions: json!({ "fetch": ["archive.org"] }),
        status: ExtensionStatus::Enabled,
    }
}

pub async fn source_crud<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    let s = repos.sources.insert(local("b", "Séries")).await.unwrap();
    assert_eq!(s.created_at_ms, START_MS);
    assert_eq!(s.current_generation, 0);
    assert_eq!(s.last_scan_at_ms, None);
    let smb = NewSource {
        kind: SourceKind::Smb,
        credential_ref: Some("smb:nas".into()),
        ..local("a", "Films")
    };
    repos.sources.insert(smb).await.unwrap();

    let names: Vec<_> = repos
        .sources
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(names, ["Films", "Séries"]);

    let updated = repos
        .sources
        .update(
            "a",
            SourceUpdate {
                name: "Cinéma".into(),
                location: "smb://nas/cinema".into(),
                credential_ref: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.kind, SourceKind::Smb);
    assert_eq!(repos.sources.get("a").await.unwrap(), Some(updated));

    repos.sources.delete("b").await.unwrap();
    assert_eq!(repos.sources.get("b").await.unwrap(), None);
    assert_eq!(repos.sources.list().await.unwrap().len(), 1);
}

pub async fn source_insert_conflicts_and_unknown_extension<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    repos.sources.insert(local("a", "Films")).await.unwrap();
    assert_code(repos.sources.insert(local("a", "Autre")).await, CONFLICT);
    let orphan = NewSource {
        kind: SourceKind::Extension {
            extension_id: "absent".into(),
        },
        ..local("x", "Catalogue")
    };
    assert_code(repos.sources.insert(orphan).await, NOT_FOUND);
    assert_eq!(repos.sources.list().await.unwrap().len(), 1);
}

pub async fn source_generation_and_scan_stamp<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, clock) = setup(make).await;
    repos.sources.insert(local("a", "Films")).await.unwrap();
    assert_eq!(repos.sources.begin_generation("a", 0).await.unwrap(), 1);
    assert_eq!(repos.sources.begin_generation("a", 1).await.unwrap(), 2);
    // A stale base is refused and consumes nothing.
    assert_code(repos.sources.begin_generation("a", 1).await, CONFLICT);
    clock.advance(500);
    repos.sources.mark_scanned("a").await.unwrap();
    let s = repos.sources.get("a").await.unwrap().unwrap();
    assert_eq!(s.current_generation, 2);
    assert_eq!(s.last_scan_at_ms, Some(START_MS + 500));
}

pub async fn source_operations_on_unknown_id_are_not_found<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    let update = SourceUpdate {
        name: "x".into(),
        location: "/x".into(),
        credential_ref: None,
    };
    assert_code(repos.sources.update("nope", update).await, NOT_FOUND);
    assert_code(repos.sources.delete("nope").await, NOT_FOUND);
    assert_code(repos.sources.begin_generation("nope", 0).await, NOT_FOUND);
    assert_code(repos.sources.mark_scanned("nope").await, NOT_FOUND);
}

pub async fn upsert_keeps_id_and_link_and_clears_missing<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    repos.sources.insert(local("s", "Films")).await.unwrap();
    repos
        .media
        .upsert_files("s", 1, &[file("f1", "a.mkv", 100)])
        .await
        .unwrap();
    repos.media.insert_item(movie("m1")).await.unwrap();
    repos.media.link_file("f1", "m1").await.unwrap();
    repos.media.mark_missing("s", &ids(["f1"])).await.unwrap();

    // Seen again by generation 2 under a fresh id: the row keeps its identity.
    repos
        .media
        .upsert_files("s", 2, &[file("other", "a.mkv", 200)])
        .await
        .unwrap();
    let files = repos.media.list_files("s").await.unwrap();
    assert_eq!(files.len(), 1);
    let f = &files[0];
    assert_eq!(f.id, "f1");
    assert_eq!(f.media_item_id.as_deref(), Some("m1"));
    assert_eq!((f.size, f.generation, f.missing_since_ms), (200, 2, None));
}

pub async fn upsert_is_atomic_and_needs_a_source<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    assert_code(
        repos
            .media
            .upsert_files("nope", 1, &[file("f", "a.mkv", 1)])
            .await,
        NOT_FOUND,
    );

    repos.sources.insert(local("s", "Films")).await.unwrap();
    repos
        .media
        .upsert_files("s", 1, &[file("f1", "a.mkv", 1)])
        .await
        .unwrap();
    // "f1" is taken by another path: the whole batch is refused.
    let batch = [file("f2", "b.mkv", 1), file("f1", "c.mkv", 1)];
    assert_code(repos.media.upsert_files("s", 2, &batch).await, CONFLICT);
    let paths: Vec<_> = repos
        .media
        .list_files("s")
        .await
        .unwrap()
        .into_iter()
        .map(|f| f.rel_path)
        .collect();
    assert_eq!(paths, ["a.mkv"]);
}

pub async fn mark_missing_only_stamps_given_present_files<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, clock) = setup(make).await;
    repos.sources.insert(local("s", "Films")).await.unwrap();
    repos.sources.insert(local("t", "Autre")).await.unwrap();
    let batch = [file("f1", "a.mkv", 1), file("f2", "b.mkv", 1)];
    repos.media.upsert_files("s", 1, &batch).await.unwrap();
    repos
        .media
        .upsert_files("t", 1, &[file("g1", "a.mkv", 1)])
        .await
        .unwrap();

    clock.advance(10);
    // "g1" belongs to another source and "nope" does not exist: both ignored.
    let batch = ids(["f2", "g1", "nope"]);
    assert_eq!(repos.media.mark_missing("s", &batch).await.unwrap(), 1);
    // Already missing: the first date is kept.
    clock.advance(10);
    assert_eq!(
        repos.media.mark_missing("s", &ids(["f2"])).await.unwrap(),
        0
    );
    assert_eq!(repos.media.mark_missing("s", &[]).await.unwrap(), 0);

    let missing: Vec<_> = repos
        .media
        .list_files("s")
        .await
        .unwrap()
        .into_iter()
        .map(|f| (f.id, f.missing_since_ms))
        .collect();
    assert_eq!(
        missing,
        [("f1".into(), None), ("f2".into(), Some(START_MS + 10))]
    );
    assert_eq!(
        repos.media.list_files("t").await.unwrap()[0].missing_since_ms,
        None
    );
}

pub async fn purge_removes_old_missing_files_but_keeps_works_and_progress<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, clock) = setup(make).await;
    repos.sources.insert(local("s", "Films")).await.unwrap();
    repos.sources.insert(local("o", "Autre")).await.unwrap();
    let batch = [file("old", "a.mkv", 1), file("new", "b.mkv", 1)];
    repos.media.upsert_files("s", 1, &batch).await.unwrap();
    let other = [file("other", "a.mkv", 1)];
    repos.media.upsert_files("o", 1, &other).await.unwrap();
    repos
        .media
        .mark_missing("o", &ids(["other"]))
        .await
        .unwrap();
    repos.media.insert_item(movie("m1")).await.unwrap();
    repos.media.link_file("old", "m1").await.unwrap();
    repos.progress.save("m1", 42).await.unwrap();

    repos
        .media
        .upsert_files("s", 2, &[file("new", "b.mkv", 1)])
        .await
        .unwrap();
    repos.media.mark_missing("s", &ids(["old"])).await.unwrap();
    clock.advance(100);
    repos.media.mark_missing("s", &ids(["new"])).await.unwrap();

    assert_eq!(repos.media.purge_missing("s", START_MS).await.unwrap(), 1);
    // Another source's expired file is left to that source's own purge.
    assert_eq!(repos.media.list_files("o").await.unwrap().len(), 1);
    let ids: Vec<_> = repos
        .media
        .list_files("s")
        .await
        .unwrap()
        .into_iter()
        .map(|f| f.id)
        .collect();
    assert_eq!(ids, ["new"]);
    assert!(repos.media.get_item("m1").await.unwrap().is_some());
    assert_eq!(
        repos.progress.get("m1").await.unwrap().unwrap().position_ms,
        42
    );
}

pub async fn audio_tags_follow_the_version_of_their_file<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, clock) = setup(make).await;
    repos.sources.insert(local("s", "Musique")).await.unwrap();
    let tags = AudioTags {
        title: Some("Été indien".into()),
        artist: Some("Joe Dassin".into()),
        album_artist: Some("Joe Dassin".into()),
        album: Some("Joe Dassin".into()),
        track: Some(4),
        disc: Some(1),
        duration_ms: Some(240_000),
    };
    let tagged = |id: &str, size: u64| NewMediaFile {
        audio_tags: Some(tags.clone()),
        ..file(id, "a.flac", size)
    };
    let has_tags = || async {
        let files = repos.media.list_files("s").await.unwrap();
        files[0].has_audio_tags
    };
    repos
        .media
        .upsert_files("s", 1, &[tagged("f1", 1)])
        .await
        .unwrap();
    assert!(has_tags().await);
    assert_eq!(
        repos.media.audio_tags("f1").await.unwrap(),
        Some(tags.clone())
    );

    // Seen unchanged without a new read: the tags stay.
    repos
        .media
        .upsert_files("s", 2, &[file("x", "a.flac", 1)])
        .await
        .unwrap();
    assert!(has_tags().await);
    // Changed without a new read: they described the old version.
    repos
        .media
        .upsert_files("s", 3, &[file("x", "a.flac", 2)])
        .await
        .unwrap();
    assert!(!has_tags().await);
    assert_eq!(repos.media.audio_tags("f1").await.unwrap(), None);

    // Read again: stored under the row's id, not the fresh one.
    repos
        .media
        .upsert_files("s", 4, &[tagged("x", 2)])
        .await
        .unwrap();
    assert_eq!(repos.media.audio_tags("f1").await.unwrap(), Some(tags));
    assert_eq!(repos.media.audio_tags("x").await.unwrap(), None);

    // Purging the file purges its tags.
    repos.media.mark_missing("s", &ids(["f1"])).await.unwrap();
    clock.advance(1);
    assert_eq!(repos.media.purge_missing("s", START_MS).await.unwrap(), 1);
    assert_eq!(repos.media.audio_tags("f1").await.unwrap(), None);
}

pub async fn deleting_a_source_removes_its_files<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    repos.sources.insert(local("s", "Films")).await.unwrap();
    repos.sources.insert(local("t", "Autre")).await.unwrap();
    repos
        .media
        .upsert_files("s", 1, &[file("f1", "a.mkv", 1)])
        .await
        .unwrap();
    repos
        .media
        .upsert_files("t", 1, &[file("g1", "a.mkv", 1)])
        .await
        .unwrap();
    repos.sources.delete("s").await.unwrap();
    assert!(repos.media.list_files("s").await.unwrap().is_empty());
    assert_eq!(repos.media.list_files("t").await.unwrap().len(), 1);
}

pub async fn items_insert_get_and_link<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    let item = repos.media.insert_item(movie("m1")).await.unwrap();
    assert_eq!((item.added_at_ms, item.updated_at_ms), (START_MS, START_MS));
    assert!(!item.favorite && !item.watched && !item.match_locked);
    assert_eq!(item.match_confidence, None);
    assert_eq!(repos.media.get_item("m1").await.unwrap(), Some(item));
    assert_eq!(repos.media.get_item("nope").await.unwrap(), None);
    assert_code(repos.media.insert_item(movie("m1")).await, CONFLICT);

    repos.sources.insert(local("s", "Films")).await.unwrap();
    repos
        .media
        .upsert_files("s", 1, &[file("f1", "a.mkv", 1)])
        .await
        .unwrap();
    assert_code(repos.media.link_file("f1", "nope").await, NOT_FOUND);
    assert_code(repos.media.link_file("nope", "m1").await, NOT_FOUND);
    // Both unknown: the file is reported, by every implementation.
    let err = repos.media.link_file("nope", "nope").await.unwrap_err();
    assert!(err.message.starts_with("Fichier"), "{err:?}");
}

pub async fn item_files_are_listed_by_source_then_path<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    repos.media.insert_item(movie("m1")).await.unwrap();
    repos.media.insert_item(movie("m2")).await.unwrap();
    for id in ["b", "a"] {
        repos.sources.insert(local(id, id)).await.unwrap();
    }
    repos
        .media
        .upsert_files("b", 1, &[file("b1", "z.mkv", 1), file("b2", "a.mkv", 1)])
        .await
        .unwrap();
    repos
        .media
        .upsert_files(
            "a",
            1,
            &[file("a1", "y.mkv", 1), file("a2", "other.mkv", 1)],
        )
        .await
        .unwrap();
    for (file_id, item) in [("b1", "m1"), ("b2", "m1"), ("a1", "m1"), ("a2", "m2")] {
        repos.media.link_file(file_id, item).await.unwrap();
    }
    repos.media.mark_missing("b", &ids(["b2"])).await.unwrap();

    let files = repos.media.list_item_files("m1").await.unwrap();
    let listed: Vec<_> = files
        .iter()
        .map(|f| (f.id.as_str(), f.missing_since_ms.is_some()))
        .collect();
    assert_eq!(listed, [("a1", false), ("b2", true), ("b1", false)]);
    assert!(
        repos
            .media
            .list_item_files("nope")
            .await
            .unwrap()
            .is_empty()
    );
}

pub async fn progress_save_get_clear<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, clock) = setup(make).await;
    assert_code(repos.progress.save("nope", 1).await, NOT_FOUND);
    repos.media.insert_item(movie("m1")).await.unwrap();
    assert_eq!(repos.progress.get("m1").await.unwrap(), None);
    repos.progress.save("m1", 10).await.unwrap();
    clock.advance(5);
    let saved = repos.progress.save("m1", 20).await.unwrap();
    assert_eq!((saved.position_ms, saved.updated_at_ms), (20, START_MS + 5));
    assert_eq!(repos.progress.get("m1").await.unwrap(), Some(saved));
    repos.progress.clear("m1").await.unwrap();
    repos.progress.clear("m1").await.unwrap();
    assert_eq!(repos.progress.get("m1").await.unwrap(), None);
}

pub async fn devices_lifecycle<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, clock) = setup(make).await;
    let phone = |id: &str, hash: u8| NewDevice {
        id: id.into(),
        name: format!("Téléphone {id}"),
        token_hash: vec![hash; 32],
    };
    repos.devices.insert(phone("b", 2)).await.unwrap();
    clock.advance(1);
    repos.devices.insert(phone("a", 1)).await.unwrap();
    let ids: Vec<_> = repos
        .devices
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|d| d.id)
        .collect();
    assert_eq!(ids, ["b", "a"]);

    clock.advance(1);
    repos.devices.touch("a").await.unwrap();
    let found = repos
        .devices
        .find_by_token_hash(&[1; 32])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (found.id.as_str(), found.last_seen_ms),
        ("a", Some(START_MS + 2))
    );
    assert_eq!(
        repos.devices.find_by_token_hash(&[9; 32]).await.unwrap(),
        None
    );

    repos.devices.delete("a").await.unwrap();
    assert_eq!(
        repos.devices.find_by_token_hash(&[1; 32]).await.unwrap(),
        None
    );
    assert_code(repos.devices.delete("a").await, NOT_FOUND);
    assert_code(repos.devices.touch("a").await, NOT_FOUND);
}

pub async fn devices_reject_duplicate_id_or_token<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, _) = setup(make).await;
    let device = |id: &str, hash: u8| NewDevice {
        id: id.into(),
        name: "Téléphone".into(),
        token_hash: vec![hash; 32],
    };
    repos.devices.insert(device("a", 1)).await.unwrap();
    assert_code(repos.devices.insert(device("a", 2)).await, CONFLICT);
    assert_code(repos.devices.insert(device("b", 1)).await, CONFLICT);
    assert_eq!(repos.devices.list().await.unwrap().len(), 1);
}

pub async fn extensions_lifecycle_and_cascade<F, Fut>(make: F)
where
    F: FnOnce(Arc<ManualClock>) -> Fut,
    Fut: Future<Output = Repositories>,
{
    let (repos, clock) = setup(make).await;
    repos
        .extensions
        .save(extension("films", "1.0.0"))
        .await
        .unwrap();
    clock.advance(7);
    let updated = repos
        .extensions
        .save(extension("films", "1.1.0"))
        .await
        .unwrap();
    assert_eq!(updated.version, "1.1.0");
    assert_eq!(
        (updated.installed_at_ms, updated.updated_at_ms),
        (START_MS, START_MS + 7)
    );
    assert_eq!(
        updated.granted_permissions,
        json!({ "fetch": ["archive.org"] })
    );

    repos
        .extensions
        .set_status("films", ExtensionStatus::Crashed)
        .await
        .unwrap();
    let got = repos.extensions.get("films").await.unwrap().unwrap();
    assert_eq!(got.status, ExtensionStatus::Crashed);
    assert_code(
        repos
            .extensions
            .set_status("nope", ExtensionStatus::Running)
            .await,
        NOT_FOUND,
    );

    let catalogue = NewSource {
        kind: SourceKind::Extension {
            extension_id: "films".into(),
        },
        ..local("cat", "Catalogue")
    };
    let source = repos.sources.insert(catalogue).await.unwrap();
    assert_eq!(
        source.kind,
        SourceKind::Extension {
            extension_id: "films".into()
        }
    );
    repos
        .media
        .upsert_files("cat", 1, &[file("f1", "film.mp4", 1)])
        .await
        .unwrap();

    repos.extensions.delete("films").await.unwrap();
    assert!(repos.extensions.list().await.unwrap().is_empty());
    assert_eq!(repos.sources.get("cat").await.unwrap(), None);
    assert!(repos.media.list_files("cat").await.unwrap().is_empty());
    assert_code(repos.extensions.delete("films").await, NOT_FOUND);
}
