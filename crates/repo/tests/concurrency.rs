//! Concurrent writers on a real WAL database file (several pooled connections).

use std::sync::Arc;

use om_core::testing::ManualClock;
use om_core::{NewMediaFile, NewSource, SourceKind};
use tokio::task::JoinSet;

const SCANS: usize = 8;
const BATCHES: usize = 20;

#[tokio::test]
async fn parallel_scans_never_fail_with_database_locked() {
    let dir = tempfile::tempdir().unwrap();
    let repos = om_repo::open(&dir.path().join("db.sqlite"), Arc::new(ManualClock::new(0)))
        .await
        .unwrap();
    for s in 0..SCANS {
        repos
            .sources
            .insert(NewSource {
                id: format!("s{s}"),
                kind: SourceKind::Local,
                name: format!("Source {s}"),
                location: format!("/srv/{s}"),
                credential_ref: None,
            })
            .await
            .unwrap();
    }

    let mut scans = JoinSet::new();
    for s in 0..SCANS {
        let media = repos.media.clone();
        scans.spawn(async move {
            for b in 0..BATCHES {
                let files: Vec<_> = (0..10)
                    .map(|f| NewMediaFile {
                        id: format!("s{s}-b{b}-f{f}"),
                        rel_path: format!("b{b}/f{f}.mkv"),
                        size: 1,
                        mtime_ms: 0,
                        audio_tags: None,
                    })
                    .collect();
                media.upsert_files(&format!("s{s}"), 1, &files).await?;
            }
            Ok::<_, om_core::AppError>(())
        });
    }
    while let Some(result) = scans.join_next().await {
        result.unwrap().unwrap();
    }
    for s in 0..SCANS {
        let files = repos.media.list_files(&format!("s{s}")).await.unwrap();
        assert_eq!(files.len(), BATCHES * 10);
    }
}
