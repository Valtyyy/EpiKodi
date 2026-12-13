//! Audio tags (ARCHITECTURE §4, scan step 4): music is recognized by its tags
//! first, then by the `Artist/Album/` folder layout.

use std::sync::Arc;

use async_trait::async_trait;

use crate::recognition::is_category_folder;
use crate::{EntryRef, SourceEntry, SourceError, SourceProvider};

/// What a track says about itself. Every field is optional: tags are often
/// partial, and the folder layout fills the gaps (`or`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioTags {
    pub title: Option<String>,
    /// Track artist; may differ from the album artist on a compilation.
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    /// Never 0: a 0 in a tag means "unknown".
    pub track: Option<u32>,
    /// Never 0, like `track` (`track.disc >= 1` in the schema).
    pub disc: Option<u32>,
    pub duration_ms: Option<u64>,
}

impl AudioTags {
    /// Keeps every field already known, takes the others from `fallback`.
    /// Field by field: a file tagged with a title only still gets its album
    /// from its folder. A tagged artist without an album artist is also the
    /// album artist: most files lack that tag, and a folder name in its place
    /// (`Musique/Album/`) would group the album under the wrong artist.
    pub fn or(self, fallback: AudioTags) -> AudioTags {
        AudioTags {
            title: self.title.or(fallback.title),
            album_artist: self
                .album_artist
                .or_else(|| self.artist.clone())
                .or(fallback.album_artist),
            artist: self.artist.or(fallback.artist),
            album: self.album.or(fallback.album),
            track: self.track.or(fallback.track),
            disc: self.disc.or(fallback.disc),
            duration_ms: self.duration_ms.or(fallback.duration_ms),
        }
    }

    /// Fallback read from the path, for `…/Artist/Album/01 - Title.ext`.
    ///
    /// The two folders are only used when both exist: a file at the root of a
    /// source, or one folder deep, has no reliable artist or album. A library
    /// folder (`Musique/`, `Music/`) does not count: `Musique/Discovery/` names
    /// no artist. The title always comes from the file name, without its
    /// leading track number.
    pub fn from_path(entry: &EntryRef) -> AudioTags {
        let parts: Vec<&str> = entry.components().collect();
        let (folders, file) = parts.split_at(parts.len() - 1);
        let folders: Vec<&str> = folders
            .iter()
            .copied()
            .filter(|folder| !is_category_folder(folder))
            .collect();
        let stem = file[0]
            .rsplit_once('.')
            .map_or(file[0], |(stem, _)| stem)
            .trim();
        let (track, title) = split_track_number(stem);
        let (artist, album) = match folders.as_slice() {
            [.., artist, album] => (non_empty(artist), non_empty(album)),
            _ => (None, None),
        };
        AudioTags {
            title: non_empty(title),
            album_artist: artist.clone(),
            artist,
            album,
            track,
            ..AudioTags::default()
        }
    }
}

/// Extensions read for tags. `.mp4` is left out: on a media source it is
/// almost always a video.
const AUDIO_EXTENSIONS: &[&str] = &[
    "aac", "aif", "aifc", "aiff", "ape", "flac", "m4a", "m4b", "mp3", "mpc", "oga", "ogg", "opus",
    "spx", "wav", "wv",
];

/// Whether the scan reads tags for this file, by its extension.
pub fn is_audio(entry: &EntryRef) -> bool {
    entry.as_str().rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty()
            && !stem.ends_with('/')
            && AUDIO_EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

/// `"01 - Title"`, `"01. Title"`, `"01 Title"` → `(Some(1), "Title")`.
/// A name that is only digits (`"1979"`) is a title, not a track number.
fn split_track_number(stem: &str) -> (Option<u32>, &str) {
    let digits = stem.len() - stem.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 || digits > 3 {
        return (None, stem);
    }
    let rest = &stem[digits..];
    let title = rest.trim_start_matches([' ', '-', '.', '_']);
    if title.is_empty() || title.len() == rest.len() {
        return (None, stem);
    }
    let track = stem[..digits].parse().ok().filter(|&n| n > 0);
    (track, title.trim())
}

fn non_empty(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

/// Reads the tags of an audio file through its source, so a file on a share is
/// read like a local one (ARCHITECTURE §3: tag reading runs on the bounded
/// `spawn_blocking` pool).
#[async_trait]
pub trait AudioTagReader: Send + Sync {
    /// `Ok` with empty or partial tags when the file has none or cannot be
    /// parsed: an untagged file never stops the scan. `Err` only when the
    /// source itself failed, so the scan can tell an outage from a bad file (C6).
    async fn read(
        &self,
        provider: Arc<dyn SourceProvider>,
        entry: &SourceEntry,
    ) -> Result<AudioTags, SourceError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(p: &str) -> AudioTags {
        AudioTags::from_path(&EntryRef::new(p).unwrap())
    }

    #[test]
    fn reads_artist_album_and_track_from_the_layout() {
        assert_eq!(
            path("Musique/Daft Punk/Discovery/03 - Digital Love.flac"),
            AudioTags {
                title: Some("Digital Love".into()),
                artist: Some("Daft Punk".into()),
                album_artist: Some("Daft Punk".into()),
                album: Some("Discovery".into()),
                track: Some(3),
                ..AudioTags::default()
            }
        );
    }

    #[test]
    fn accepts_the_usual_track_separators() {
        for name in ["07 Song.mp3", "07. Song.mp3", "07-Song.mp3", "7 _ Song.mp3"] {
            let tags = path(&format!("A/B/{name}"));
            assert_eq!(
                (tags.track, tags.title.as_deref()),
                (Some(7), Some("Song")),
                "{name}"
            );
        }
    }

    #[test]
    fn a_number_alone_or_glued_is_part_of_the_title() {
        assert_eq!(path("A/B/1979.mp3").title.as_deref(), Some("1979"));
        assert_eq!(path("A/B/1979.mp3").track, None);
        assert_eq!(
            path("A/B/99Luftballons.mp3").title.as_deref(),
            Some("99Luftballons")
        );
        assert_eq!(path("A/B/2024 - Live.mp3").track, None);
    }

    #[test]
    fn needs_two_folders_for_artist_and_album() {
        let tags = path("Albums/track.ogg");
        assert_eq!((tags.artist, tags.album), (None, None));
        assert_eq!(tags.title.as_deref(), Some("track"));
        assert_eq!(path("song.mp3").title.as_deref(), Some("song"));
    }

    #[test]
    fn a_library_folder_is_not_an_artist() {
        let tags = path("Musique/Discovery/01 - One More Time.mp3");
        assert_eq!((tags.artist, tags.album), (None, None));
        let tags = path("Music/Daft Punk/Discovery/01 - One More Time.mp3");
        assert_eq!(tags.artist.as_deref(), Some("Daft Punk"));
    }

    #[test]
    fn recognizes_audio_by_extension() {
        let audio = |p: &str| is_audio(&EntryRef::new(p).unwrap());
        assert!(audio("A/B/01 - x.FLAC"));
        assert!(audio("x.opus"));
        assert!(!audio("Films/x.mkv"));
        assert!(!audio("Films/x.mp4"));
        assert!(!audio("README"));
        assert!(!audio("A/.mp3"));
    }

    #[test]
    fn a_tagged_artist_is_the_album_artist_before_any_folder() {
        let tags = AudioTags {
            artist: Some("Daft Punk".into()),
            album: Some("Discovery".into()),
            ..AudioTags::default()
        };
        let merged = tags.or(path("Musique/Discovery/03 - Digital Love.flac"));
        assert_eq!(merged.album_artist.as_deref(), Some("Daft Punk"));
        assert_eq!(merged.artist.as_deref(), Some("Daft Punk"));
    }

    #[test]
    fn tags_win_field_by_field() {
        let tags = AudioTags {
            title: Some("Real title".into()),
            track: Some(1),
            ..AudioTags::default()
        };
        let merged = tags.or(path("Artist/Album/09 - file name.mp3"));
        assert_eq!(merged.title.as_deref(), Some("Real title"));
        assert_eq!(merged.track, Some(1));
        assert_eq!(merged.album.as_deref(), Some("Album"));
        assert_eq!(merged.artist.as_deref(), Some("Artist"));
    }
}
