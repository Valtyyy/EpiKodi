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
    StreamGateway,
};
use remote_api::LoopbackStreamGateway;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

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
        Ok(PlaybackLocator::Gateway {
            entry: file.entry.clone(),
            size: file.size
        })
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

/// What mpv sends at a seek: one `Range` request on a new connection.
async fn ranged_get(port: u16, path: &str, range: &str) -> (String, Vec<u8>) {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: {range}\r\nConnection: close\r\n\r\n"
    );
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

async fn read_exact_at(
    p: &SmbSourceProvider,
    entry: &om_core::EntryRef,
    offset: u64,
    len: usize,
) -> Vec<u8> {
    let mut out = vec![0; len];
    let mut filled = 0;
    while filled < len {
        let n = p
            .read_at(entry, offset + filled as u64, &mut out[filled..])
            .await
            .unwrap();
        assert_ne!(n, 0, "end of file before {len} bytes");
        filled += n;
    }
    out
}

#[tokio::test]
#[ignore = "needs the Samba test server (tests/samba)"]
async fn seeks_in_a_share_file_through_the_loopback_gateway() {
    let p = Arc::new(provider(
        &format!("smb://tester@{}/secure", server()),
        Some("secret"),
    ));
    let file = files(&p)
        .await
        .into_iter()
        .max_by_key(|e| e.size)
        .expect("at least one file");
    let Ok(PlaybackLocator::Gateway { entry, size }) = p.locate(&file.entry).await else {
        panic!("a share file goes through the gateway");
    };
    assert!(size > 3 << 20, "the 16 MiB fixture: {size}");
    let gateway = LoopbackStreamGateway::new();
    let target = gateway.open(p.clone(), entry.clone(), size).await.unwrap();
    let url = target.to_mpv_arg();
    let port = gateway.listen().await.unwrap().port();
    let path = url
        .strip_prefix(&format!("http://127.0.0.1:{port}"))
        .expect("a loopback target");

    // A seek to the middle, across a 1 MiB block boundary.
    let start = size / 2 - 1000;
    let len = (2 << 20) + 17;
    let end = start + len as u64 - 1;
    let (head, bytes) = ranged_get(port, path, &format!("bytes={start}-{end}")).await;
    assert!(head.starts_with("HTTP/1.1 206"), "{head}");
    assert!(
        head.contains(&format!("content-range: bytes {start}-{end}/{size}")),
        "{head}"
    );
    assert_eq!(bytes, read_exact_at(&p, &entry, start, len).await);

    // The end of the file, like the Matroska index read before playing.
    let (head, bytes) = ranged_get(port, path, "bytes=-4096").await;
    assert!(head.starts_with("HTTP/1.1 206"), "{head}");
    assert_eq!(bytes, read_exact_at(&p, &entry, size - 4096, 4096).await);

    gateway.close();
    let (head, _) = ranged_get(port, path, "bytes=0-0").await;
    assert!(head.starts_with("HTTP/1.1 404"), "{head}");
}
