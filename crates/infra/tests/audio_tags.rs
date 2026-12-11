//! `LoftyTagReader` against files built byte by byte and served by an
//! in-memory source, like a share would.

use std::sync::Arc;

use infra::LoftyTagReader;
use om_core::testing::MemorySourceProvider;
use om_core::{AudioTagReader, AudioTags, EntryRef, SourceEntry, SourceError, SourceProvider};
use tokio::sync::Semaphore;

fn syncsafe(n: usize) -> [u8; 4] {
    [
        (n >> 21) as u8 & 0x7f,
        (n >> 14) as u8 & 0x7f,
        (n >> 7) as u8 & 0x7f,
        n as u8 & 0x7f,
    ]
}

/// ID3v2.4 tag with UTF-8 text frames, followed by `padding` zero bytes.
fn id3v24(frames: &[(&str, &str)], padding: usize) -> Vec<u8> {
    let mut body = Vec::new();
    for (id, text) in frames {
        body.extend_from_slice(id.as_bytes());
        body.extend_from_slice(&syncsafe(text.len() + 1));
        body.extend_from_slice(&[0, 0, 3]);
        body.extend_from_slice(text.as_bytes());
    }
    body.resize(body.len() + padding, 0);
    let mut tag = b"ID3\x04\x00\x00".to_vec();
    tag.extend_from_slice(&syncsafe(body.len()));
    tag.extend(body);
    tag
}

/// `n` silent MPEG-1 Layer III frames, 128 kbit/s, 44.1 kHz: 417 bytes and
/// 1152 samples each.
fn mpeg_frames(n: usize) -> Vec<u8> {
    let mut frame = vec![0; 417];
    frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
    frame.repeat(n)
}

/// FLAC with a STREAMINFO of `seconds` at 44.1 kHz and the given comments.
fn flac(seconds: u64, comments: &[&str]) -> Vec<u8> {
    let mut out = b"fLaC".to_vec();
    let mut info = vec![0x10, 0x00, 0x10, 0x00, 0, 0, 0, 0, 0, 0];
    let packed: u64 = (44_100 << 44) | (1 << 41) | (15 << 36) | (44_100 * seconds);
    info.extend_from_slice(&packed.to_be_bytes());
    info.extend_from_slice(&[0; 16]);
    out.push(0x00);
    out.extend_from_slice(&(info.len() as u32).to_be_bytes()[1..]);
    out.extend(info);

    let mut vorbis = Vec::new();
    vorbis.extend_from_slice(&4u32.to_le_bytes());
    vorbis.extend_from_slice(b"test");
    vorbis.extend_from_slice(&(comments.len() as u32).to_le_bytes());
    for c in comments {
        vorbis.extend_from_slice(&(c.len() as u32).to_le_bytes());
        vorbis.extend_from_slice(c.as_bytes());
    }
    out.push(0x80 | 4);
    out.extend_from_slice(&(vorbis.len() as u32).to_be_bytes()[1..]);
    out.extend(vorbis);
    out
}

async fn read(
    contents: &[u8],
    source: &Arc<MemorySourceProvider>,
) -> Result<AudioTags, SourceError> {
    source.put("Artist/Album/track", contents, 0);
    let entry = SourceEntry {
        entry: EntryRef::new("Artist/Album/track").unwrap(),
        size: contents.len() as u64,
        modified_ms: 0,
    };
    let provider: Arc<dyn SourceProvider> = source.clone();
    LoftyTagReader::new(Arc::new(Semaphore::new(2)))
        .read(provider, &entry)
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_vorbis_comments_and_duration_from_flac() {
    let file = flac(
        3,
        &[
            "TITLE=Digital Love",
            "ARTIST=Daft Punk",
            "ALBUMARTIST=Daft Punk",
            "ALBUM=Discovery",
            "TRACKNUMBER=3",
            "DISCNUMBER=1",
        ],
    );
    let tags = read(&file, &Arc::default()).await.unwrap();
    assert_eq!(
        tags,
        AudioTags {
            title: Some("Digital Love".into()),
            artist: Some("Daft Punk".into()),
            album_artist: Some("Daft Punk".into()),
            album: Some("Discovery".into()),
            track: Some(3),
            disc: Some(1),
            duration_ms: Some(3_000),
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_id3v2_from_mp3() {
    let mut file = id3v24(
        &[
            ("TIT2", "Été indien"),
            ("TPE1", "Joe Dassin"),
            ("TPE2", "Various Artists"),
            ("TALB", "Best of"),
            ("TRCK", "4/12"),
            ("TPOS", "2"),
        ],
        0,
    );
    file.extend(mpeg_frames(40));
    let tags = read(&file, &Arc::default()).await.unwrap();
    assert_eq!(tags.title.as_deref(), Some("Été indien"));
    assert_eq!(tags.artist.as_deref(), Some("Joe Dassin"));
    assert_eq!(tags.album_artist.as_deref(), Some("Various Artists"));
    assert_eq!(tags.album.as_deref(), Some("Best of"));
    assert_eq!((tags.track, tags.disc), (Some(4), Some(2)));
    assert!(tags.duration_ms.is_some_and(|ms| ms > 0), "{tags:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_audio_after_a_tag_larger_than_one_block() {
    let mut file = id3v24(&[("TIT2", "Long")], 3 * 1024 * 1024);
    file.extend(mpeg_frames(40));
    let tags = read(&file, &Arc::default()).await.unwrap();
    assert_eq!(tags.title.as_deref(), Some("Long"));
    assert!(tags.duration_ms.is_some_and(|ms| ms > 0), "{tags:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn untagged_or_unknown_files_give_empty_tags_not_errors() {
    let source = Arc::default();
    let bare = read(&mpeg_frames(40), &source).await.unwrap();
    assert_eq!((bare.title.clone(), bare.artist.clone()), (None, None));
    assert!(bare.duration_ms.is_some());

    for junk in [&b"not audio at all"[..], b"", b"fLaC\x00\x00"] {
        assert_eq!(
            read(junk, &source).await,
            Ok(AudioTags::default()),
            "{junk:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_source_is_an_error_not_an_untagged_file() {
    let source = Arc::new(MemorySourceProvider::default());
    source.set_unreachable(true);
    let result = read(&flac(1, &["TITLE=x"]), &source).await;
    assert!(
        matches!(result, Err(SourceError::Unreachable(_))),
        "{result:?}"
    );
}
