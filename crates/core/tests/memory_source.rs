use futures_util::StreamExt;
use om_core::testing::MemorySourceProvider;
use om_core::{EntryRef, PlaybackLocator, SourceError, SourceHealth, SourceProvider};

fn provider() -> MemorySourceProvider {
    let p = MemorySourceProvider::default();
    p.put("Films/a.mkv", b"hello world", 1_000);
    p.put("Films/b.mkv", b"bb", 2_000);
    p.put("Musique/c.flac", b"c", 3_000);
    p
}

#[tokio::test]
async fn lists_every_entry_with_size_and_date() {
    let entries: Vec<_> = provider().enumerate().collect().await;
    let entries: Vec<_> = entries.into_iter().map(Result::unwrap).collect();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].entry.as_str(), "Films/a.mkv");
    assert_eq!((entries[0].size, entries[0].modified_ms), (11, 1_000));
}

#[tokio::test]
async fn outage_mid_listing_ends_with_an_error() {
    let p = provider();
    p.fail_enumeration_after(Some(1));
    let items: Vec<_> = p.enumerate().collect().await;
    assert_eq!(items.len(), 2);
    assert!(items[0].is_ok());
    assert!(matches!(items[1], Err(SourceError::Unreachable(_))));
}

#[tokio::test]
async fn unreachable_source_lists_nothing_and_reports_it() {
    let p = provider();
    p.set_unreachable(true);
    assert_eq!(p.health().await, SourceHealth::Unreachable);
    let items: Vec<_> = p.enumerate().collect().await;
    assert!(matches!(
        items.as_slice(),
        [Err(SourceError::Unreachable(_))]
    ));
}

#[tokio::test]
async fn reads_at_offset_and_locates_through_the_gateway() {
    let p = provider();
    let entry = EntryRef::new("Films/a.mkv").unwrap();
    let mut buf = [0u8; 4];
    assert_eq!(p.read_at(&entry, 6, &mut buf).await, Ok(4));
    assert_eq!(&buf, b"worl");
    assert_eq!(p.read_at(&entry, 50, &mut buf).await, Ok(0));
    assert_eq!(
        p.locate(&entry).await,
        Ok(PlaybackLocator::Gateway {
            entry: entry.clone(),
            size: 11
        })
    );
    let missing = EntryRef::new("nope.mkv").unwrap();
    assert_eq!(
        p.locate(&missing).await,
        Err(SourceError::NotFound(missing))
    );
}

#[tokio::test]
async fn outage_after_creating_the_stream_is_seen_at_first_poll() {
    let p = provider();
    let stream = p.enumerate();
    p.set_unreachable(true);
    let items: Vec<_> = stream.collect().await;
    assert!(matches!(
        items.as_slice(),
        [Err(SourceError::Unreachable(_))]
    ));
}
