//! `SmbSourceProvider` against a real Samba server, the one of `tests/samba`
//! (`secure`: tester / secret, `public`: guest). Pins the `/GUEST` logon
//! (ADR-004 rule 4), which comes from the crate's tests, not its docs.
//!
//! Needs a server, so ignored by default; the CI job `SMB (Samba)` runs it:
//! ```text
//! crates/infra/tests/samba/make-fixtures.sh
//! docker compose -f crates/infra/tests/samba/compose.yml up -d --build --wait
//! OM_SMB_TEST_HOST=127.0.0.1 OM_SMB_TEST_PORT=1445 \
//!     cargo test -p infra --test smb_samba -- --ignored
//! ```

use std::collections::BTreeSet;
use std::sync::Arc;

use futures_util::StreamExt;
use infra::{SmbLocation, SmbSourceProvider};
use om_core::testing::MemoryCredentialStore;
use om_core::{
    CredentialRef, PlaybackLocator, SourceEntry, SourceError, SourceHealth, SourceProvider,
};

fn server() -> String {
    let host = std::env::var("OM_SMB_TEST_HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let port = std::env::var("OM_SMB_TEST_PORT").unwrap_or_else(|_| "1445".into());
    format!("{host}:{port}")
}

fn provider(location: &str, password: Option<&str>) -> SmbSourceProvider {
    let store = match password {
        Some(p) => MemoryCredentialStore::with(&[("smb:test", p)]),
        None => MemoryCredentialStore::default(),
    };
    SmbSourceProvider::new(
        SmbLocation::parse(location).unwrap(),
        password.map(|_| CredentialRef::new("smb:test").unwrap()),
        Arc::new(store),
    )
}

async fn files(p: &SmbSourceProvider) -> Vec<SourceEntry> {
    p.enumerate()
        .map(|item| item.expect("complete listing"))
        .collect()
        .await
}

async fn all_items(p: &SmbSourceProvider) -> Vec<Result<SourceEntry, SourceError>> {
    p.enumerate().collect().await
}

fn names(entries: &[SourceEntry]) -> BTreeSet<String> {
    entries.iter().map(|e| e.entry.to_string()).collect()
}

#[tokio::test]
#[ignore = "needs the Samba test server (tests/samba)"]
async fn ntlm_and_guest_list_the_same_files() {
    let secure = provider(&format!("smb://tester@{}/secure", server()), Some("secret"));
    let public = provider(&format!("smb://{}/public", server()), None);
    assert_eq!(secure.health().await, SourceHealth::Online);
    assert_eq!(public.health().await, SourceHealth::Online);

    let (secure_files, public_files) = (files(&secure).await, files(&public).await);
    assert!(!secure_files.is_empty());
    assert_eq!(names(&secure_files), names(&public_files));
    assert!(
        secure_files
            .iter()
            .all(|e| e.modified_ms > 1_000_000_000_000)
    );
}

#[tokio::test]
#[ignore = "needs the Samba test server (tests/samba)"]
async fn reads_a_file_through_the_gateway_contract() {
    let p = provider(&format!("smb://tester@{}/secure", server()), Some("secret"));
    let file = files(&p)
        .await
        .into_iter()
        .max_by_key(|e| e.size)
        .expect("at least one file");
    assert_eq!(
        p.locate(&file.entry).await,
        Ok(PlaybackLocator::Gateway(file.entry.clone()))
    );

    let mut total = 0u64;
    let mut buf = vec![0; 1 << 20];
    loop {
        let n = p.read_at(&file.entry, total, &mut buf).await.unwrap();
        if n == 0 {
            break;
        }
        total += n as u64;
    }
    assert_eq!(total, file.size);
}

#[tokio::test]
#[ignore = "needs the Samba test server (tests/samba)"]
async fn wrong_password_and_guest_on_secure_are_refused_credentials() {
    let wrong = provider(&format!("smb://tester@{}/secure", server()), Some("wrong"));
    let items = all_items(&wrong).await;
    assert_eq!(items, [Err(SourceError::CredentialsRefused)]);

    let guest = provider(&format!("smb://{}/secure", server()), None);
    let items = all_items(&guest).await;
    assert_eq!(items, [Err(SourceError::CredentialsRefused)]);
}

#[tokio::test]
#[ignore = "needs the Samba test server (tests/samba)"]
async fn unknown_share_is_an_outage() {
    let p = provider(&format!("smb://{}/nope", server()), None);
    let items = all_items(&p).await;
    assert!(
        matches!(&items[..], [Err(SourceError::Unreachable(_))]),
        "{items:?}"
    );
}
