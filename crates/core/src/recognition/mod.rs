//! File name recognition (ARCHITECTURE §4, « Reconnaissance »): pure functions,
//! no I/O, so that every hard case lives in the table-driven corpus of
//! `fixtures/*.yaml`.
//!
//! The confidence is a fixed score per rule, not a probability: it says how
//! much of the name was understood. Below the review threshold the work is
//! marked « à vérifier ».

mod episode;
mod movie;
mod music;
mod normalize;

pub(crate) use normalize::is_category_folder;

use crate::{AudioTags, EntryRef, MediaKind, is_audio};

/// Default « à vérifier » threshold. A movie without a year, a lone track
/// title or a show without a name fall below it.
pub const DEFAULT_REVIEW_THRESHOLD: f64 = 0.6;

/// Score of a name with no usable title (empty or a single character).
pub(crate) const UNREADABLE: f64 = 0.2;

/// What the name says about the work.
#[derive(Debug, Clone, PartialEq)]
pub enum Guess {
    Movie {
        title: String,
        year: Option<u16>,
    },
    Episode {
        show: String,
        season: u32,
        episode: u32,
        /// Last episode of a double episode (`S01E01E02`).
        episode_end: Option<u32>,
        title: Option<String>,
        /// Year written in the show name (`Doctor.Who.2005`), to tell remakes apart.
        year: Option<u16>,
    },
    /// Tags of the file, completed by the folder layout.
    Track(AudioTags),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Recognition {
    pub guess: Guess,
    /// Between 0 and 1.
    pub confidence: f64,
}

impl Recognition {
    pub fn kind(&self) -> MediaKind {
        match self.guess {
            Guess::Movie { .. } => MediaKind::Movie,
            Guess::Episode { .. } => MediaKind::Episode,
            Guess::Track(_) => MediaKind::Track,
        }
    }

    /// « À vérifier »: the work waits for a manual check.
    pub fn needs_review(&self, threshold: f64) -> bool {
        self.confidence < threshold
    }
}

/// Recognizes a file from its path and, for audio, its tags. `None` for a
/// file that is neither audio nor video (`.nfo`, `.srt`, `.jpg`).
///
/// `current_year` (from the `Clock`, see `year_from_unix_ms`) tells a release
/// year from a number in the title: `Blade.Runner.2049.1080p` has no year.
pub fn recognize(
    entry: &EntryRef,
    tags: Option<&AudioTags>,
    current_year: u16,
) -> Option<Recognition> {
    if is_audio(entry) {
        return Some(music::recognize(entry, tags));
    }
    if !is_video(entry) {
        return None;
    }
    let parts: Vec<&str> = entry.components().collect();
    let (file, folders) = parts.split_last()?;
    let stem = normalize::stem(file);
    Some(
        episode::recognize(stem, folders)
            .unwrap_or_else(|| movie::recognize(stem, folders, current_year)),
    )
}

const VIDEO_EXTENSIONS: &[&str] = &[
    "avi", "m2ts", "m4v", "mkv", "mov", "mp4", "mpeg", "mpg", "ogv", "ts", "webm", "wmv",
];

/// Whether the file is a video, by its extension.
pub fn is_video(entry: &EntryRef) -> bool {
    entry.as_str().rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty()
            && !stem.ends_with('/')
            && VIDEO_EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

/// Calendar year (UTC) of a time in milliseconds since the Unix epoch.
pub fn year_from_unix_ms(ms: u64) -> u16 {
    // Days to civil date, after H. Hinnant's `civil_from_days`, for days >= 0.
    let z = ms / 86_400_000 + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let january_or_february = mp >= 10;
    let year = yoe + era * 400 + u64::from(january_or_february);
    u16::try_from(year).unwrap_or(u16::MAX)
}

/// A title too short to search for cannot score above `UNREADABLE`.
pub(crate) fn capped(title: &str, confidence: f64) -> f64 {
    if title.chars().count() <= 1 {
        confidence.min(UNREADABLE)
    } else {
        confidence
    }
}

#[cfg(test)]
mod corpus;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_year_of_a_time() {
        assert_eq!(year_from_unix_ms(0), 1970);
        assert_eq!(year_from_unix_ms(1_709_164_800_000), 2024); // 2024-02-29
        assert_eq!(year_from_unix_ms(1_735_689_599_000), 2024); // 2024-12-31T23:59:59
        assert_eq!(year_from_unix_ms(1_735_689_600_000), 2025); // 2025-01-01
        assert_eq!(year_from_unix_ms(4_107_542_400_000), 2100); // 2100-03-01
    }
}
