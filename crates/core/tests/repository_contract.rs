//! The repository contract run against the in-memory fakes.

use std::sync::Arc;

use om_core::Repositories;
use om_core::testing::{ManualClock, MemoryRepositories};

async fn memory(clock: Arc<ManualClock>) -> Repositories {
    MemoryRepositories::new(clock).repositories()
}

om_core::repository_contract_tests!(memory);

#[tokio::test]
async fn injected_write_failures_change_nothing() {
    let memory = MemoryRepositories::new(Arc::new(ManualClock::new(0)));
    let repos = memory.repositories();
    memory.set_fail_writes(true);
    let source = om_core::NewSource {
        id: "s".into(),
        kind: om_core::SourceKind::Local,
        name: "Films".into(),
        location: "/srv".into(),
        credential_ref: None,
    };
    let err = repos.sources.insert(source).await.unwrap_err();
    assert_eq!(err.code, om_core::repository::STORAGE);
    assert!(repos.sources.list().await.unwrap().is_empty());
    let err = repos.settings.save("k", "1").await.unwrap_err();
    assert_eq!(err.code, om_core::repository::STORAGE);
}

#[tokio::test]
async fn every_set_shares_the_same_settings() {
    let memory = MemoryRepositories::new(Arc::new(ManualClock::new(0)));
    memory.repositories().settings.save("k", "1").await.unwrap();
    let rows = memory.repositories().settings.load_all().await.unwrap();
    assert_eq!(rows, [("k".to_owned(), "1".to_owned())]);
}
