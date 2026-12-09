//! `LocalFolderProvider` against a real temporary directory.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use futures_util::StreamExt;
use infra::LocalFolderProvider;
use om_core::{EntryRef, PlaybackLocator, SourceEntry, SourceError, SourceHealth, SourceProvider};
use tempfile::TempDir;
use tokio::sync::Semaphore;

fn library() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("Films/Alien (1979)")).unwrap();
    fs::create_dir_all(dir.path().join("Musique/vide")).unwrap();
    fs::write(
        dir.path().join("Films/Alien (1979)/alien.mkv"),
        b"hello world",
    )
    .unwrap();
    fs::write(dir.path().join("Films/b.mkv"), b"bb").unwrap();
    fs::write(dir.path().join("Musique/c.flac"), b"c").unwrap();
    dir
}

fn provider(root: &Path) -> LocalFolderProvider {
    LocalFolderProvider::new(root, Arc::new(Semaphore::new(2)))
}

async fn list(p: &LocalFolderProvider) -> Vec<Result<SourceEntry, SourceError>> {
    p.enumerate().collect().await
}

fn entry(rel: &str) -> EntryRef {
    EntryRef::new(rel).unwrap()
}

#[tokio::test]
async fn lists_files_with_stable_ids_size_and_date() {
    let dir = library();
    let p = provider(dir.path());

    let first: Vec<_> = list(&p).await.into_iter().map(Result::unwrap).collect();
    let ids: Vec<_> = first.iter().map(|e| e.entry.as_str()).collect();
    assert_eq!(
        ids,
        [
            "Films/Alien (1979)/alien.mkv",
            "Films/b.mkv",
            "Musique/c.flac"
        ]
    );

    let alien = &first[0];
    let modified = fs::metadata(dir.path().join(alien.entry.as_str()))
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    assert_eq!((alien.size, alien.modified_ms), (11, modified));

    let second: Vec<_> = list(&p).await.into_iter().map(Result::unwrap).collect();
    assert_eq!(first, second);
}

#[tokio::test]
async fn deleted_folder_is_unreachable_not_empty() {
    let dir = library();
    let root = dir.path().to_path_buf();
    let p = provider(&root);
    assert_eq!(p.health().await, SourceHealth::Online);

    drop(dir);

    assert_eq!(p.health().await, SourceHealth::Unreachable);
    let items = list(&p).await;
    assert!(
        matches!(items.as_slice(), [Err(SourceError::Unreachable(_))]),
        "{items:?}"
    );
    assert!(matches!(
        p.locate(&entry("Films/b.mkv")).await,
        Err(SourceError::Unreachable(_))
    ));
}

#[tokio::test]
async fn locates_files_as_local_paths() {
    let dir = library();
    let p = provider(dir.path());
    let expected = dir.path().canonicalize().unwrap().join("Films/b.mkv");
    assert_eq!(
        p.locate(&entry("Films/b.mkv")).await,
        Ok(PlaybackLocator::LocalPath(expected))
    );
    assert_eq!(
        p.locate(&entry("Films/nope.mkv")).await,
        Err(SourceError::NotFound(entry("Films/nope.mkv")))
    );
    assert_eq!(
        p.locate(&entry("Films")).await,
        Err(SourceError::NotFound(entry("Films")))
    );
    assert_eq!(
        p.locate(&entry("Films/b.mkv/x")).await,
        Err(SourceError::NotFound(entry("Films/b.mkv/x")))
    );
}

#[tokio::test]
async fn reads_at_offset() {
    let dir = library();
    let p = provider(dir.path());
    let alien = entry("Films/Alien (1979)/alien.mkv");
    let mut buf = [0u8; 4];
    assert_eq!(p.read_at(&alien, 6, &mut buf).await, Ok(4));
    assert_eq!(&buf, b"worl");
    assert_eq!(p.read_at(&alien, 9, &mut buf).await, Ok(2));
    assert_eq!(&buf[..2], b"ld");
    assert_eq!(p.read_at(&alien, 50, &mut buf).await, Ok(0));
}

#[tokio::test]
async fn symbolic_links_are_neither_listed_nor_followed_outside() {
    let dir = library();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.txt"), b"secret").unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("Films/lien")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("Films"), dir.path().join("Films/boucle")).unwrap();
    let p = provider(dir.path());

    let ids: Vec<_> = list(&p)
        .await
        .into_iter()
        .map(|e| e.unwrap().entry.to_string())
        .collect();
    assert_eq!(
        ids,
        [
            "Films/Alien (1979)/alien.mkv",
            "Films/b.mkv",
            "Musique/c.flac"
        ]
    );

    let escape = entry("Films/lien/secret.txt");
    assert_eq!(
        p.locate(&escape).await,
        Err(SourceError::InvalidEntry(escape.to_string()))
    );
    let mut buf = [0u8; 6];
    assert_eq!(
        p.read_at(&escape, 0, &mut buf).await,
        Err(SourceError::InvalidEntry(escape.to_string()))
    );
}

#[tokio::test]
async fn walk_waits_for_a_free_permit() {
    let dir = library();
    let permits = Arc::new(Semaphore::new(1));
    let p = LocalFolderProvider::new(dir.path(), Arc::clone(&permits));

    let held = permits.acquire().await.unwrap();
    let waiting = tokio::time::timeout(Duration::from_millis(100), list(&p)).await;
    assert!(waiting.is_err(), "walk ran without a permit");

    drop(held);
    assert_eq!(list(&p).await.len(), 3);
}

#[tokio::test]
async fn odd_names_are_reported_without_hiding_the_rest() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;

    let dir = library();
    let latin1 = std::ffi::OsStr::from_bytes(b"caf\xe9.mkv");
    fs::write(dir.path().join("Films").join(latin1), b"x").unwrap();
    fs::write(dir.path().join("Films/a\\b.mkv"), b"x").unwrap();
    let locked = dir.path().join("Musique/vide");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    // root ignores permissions: the folder stays readable.
    let locked_works = fs::read_dir(&locked).is_err();

    let items = list(&provider(dir.path())).await;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

    let ok: Vec<_> = items
        .iter()
        .filter_map(|i| i.as_ref().ok().map(|e| e.entry.to_string()))
        .collect();
    assert_eq!(
        ok,
        [
            "Films/Alien (1979)/alien.mkv",
            "Films/b.mkv",
            "Musique/c.flac"
        ]
    );
    let unsupported = items
        .iter()
        .filter(|i| matches!(i, Err(SourceError::Unsupported(_))))
        .count();
    assert_eq!(unsupported, 2, "{items:?}");
    if locked_works {
        assert!(
            items.contains(&Err(SourceError::Unlisted(entry("Musique/vide")))),
            "{items:?}"
        );
    }
    assert_eq!(items.len(), 5 + usize::from(locked_works));
}
