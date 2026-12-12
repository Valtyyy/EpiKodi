//! Runs the corpus of `fixtures/*.yaml`. The files are embedded at compile
//! time: the tests read nothing from disk. Every failing case is reported at
//! once, so that tuning a rule shows all it breaks.

use serde::{Deserialize, Deserializer};

use super::normalize::{head, tokenize};
use super::{DEFAULT_REVIEW_THRESHOLD, Guess, recognize};

/// Fixed, so that the corpus does not change meaning with the date.
const CURRENT_YEAR: u16 = 2026;
use crate::{AudioTags, EntryRef, MediaKind};

/// An expected value. Absent: not checked. `null`: expected to be `None`.
type Expect<T> = Option<Option<T>>;

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Expect<T>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NameCase {
    name: String,
    /// Words before the first marker.
    tokens: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    path: String,
    #[serde(default)]
    tags: Option<Tags>,
    /// `movie`, `episode`, `track`, or `none` for a file that is not a media.
    kind: String,
    #[serde(default, deserialize_with = "present")]
    title: Expect<String>,
    #[serde(default, deserialize_with = "present")]
    year: Expect<u16>,
    #[serde(default)]
    show: Option<String>,
    #[serde(default)]
    season: Option<u32>,
    #[serde(default)]
    episode: Option<u32>,
    #[serde(default, deserialize_with = "present")]
    episode_end: Expect<u32>,
    #[serde(default, deserialize_with = "present")]
    artist: Expect<String>,
    #[serde(default, deserialize_with = "present")]
    album_artist: Expect<String>,
    #[serde(default, deserialize_with = "present")]
    album: Expect<String>,
    #[serde(default, deserialize_with = "present")]
    track: Expect<u32>,
    /// « À vérifier » at the default threshold.
    #[serde(default)]
    review: Option<bool>,
    #[serde(default)]
    confidence: Option<f64>,
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Tags {
    title: Option<String>,
    artist: Option<String>,
    album_artist: Option<String>,
    album: Option<String>,
    track: Option<u32>,
    disc: Option<u32>,
}

impl From<Tags> for AudioTags {
    fn from(t: Tags) -> Self {
        AudioTags {
            title: t.title,
            artist: t.artist,
            album_artist: t.album_artist,
            album: t.album,
            track: t.track,
            disc: t.disc,
            duration_ms: None,
        }
    }
}

/// Collects mismatches as `path: field: got …, expected …`.
struct Report(Vec<String>);

impl Report {
    fn check<T: PartialEq + std::fmt::Debug>(
        &mut self,
        path: &str,
        field: &str,
        got: T,
        expected: Option<T>,
    ) {
        if let Some(expected) = expected
            && got != expected
        {
            self.0.push(format!(
                "{path}: {field}: got {got:?}, expected {expected:?}"
            ));
        }
    }

    fn finish(self, file: &str, cases: usize) {
        assert!(
            self.0.is_empty(),
            "{} of {cases} cases of {file} fail:\n{}",
            self.0.len(),
            self.0.join("\n")
        );
    }
}

fn run(file: &str, yaml: &str) {
    let cases: Vec<Case> = serde_saphyr::from_str(yaml).unwrap_or_else(|e| panic!("{file}: {e}"));
    assert!(!cases.is_empty(), "{file} is empty");
    let mut report = Report(Vec::new());
    for case in &cases {
        let entry = EntryRef::new(case.path.as_str()).expect("valid corpus path");
        let tags = case.tags.clone().map(AudioTags::from);
        let p = case.path.as_str();
        let Some(found) = recognize(&entry, tags.as_ref(), CURRENT_YEAR) else {
            report.check(p, "kind", "none", Some(case.kind.as_str()));
            continue;
        };
        let kind = match found.kind() {
            MediaKind::Movie => "movie",
            MediaKind::Episode => "episode",
            MediaKind::Track => "track",
        };
        report.check(p, "kind", kind, Some(case.kind.as_str()));
        report.check(
            p,
            "review",
            found.needs_review(DEFAULT_REVIEW_THRESHOLD),
            case.review,
        );
        if let Some(expected) = case.confidence
            && (found.confidence - expected).abs() > 1e-9
        {
            report.check(p, "confidence", found.confidence, Some(expected));
        }
        match found.guess {
            Guess::Movie { title, year } => {
                report.check(p, "title", Some(title), case.title.clone());
                report.check(p, "year", year, case.year);
            }
            Guess::Episode {
                show,
                season,
                episode,
                episode_end,
                title,
                year,
            } => {
                report.check(p, "show", show, case.show.clone());
                report.check(p, "season", season, case.season);
                report.check(p, "episode", episode, case.episode);
                report.check(p, "episode_end", episode_end, case.episode_end);
                report.check(p, "title", title, case.title.clone());
                report.check(p, "year", year, case.year);
            }
            Guess::Track(tags) => {
                report.check(p, "title", tags.title, case.title.clone());
                report.check(p, "artist", tags.artist, case.artist.clone());
                report.check(
                    p,
                    "album_artist",
                    tags.album_artist,
                    case.album_artist.clone(),
                );
                report.check(p, "album", tags.album, case.album.clone());
                report.check(p, "track", tags.track, case.track);
            }
        }
    }
    report.finish(file, cases.len());
}

#[test]
fn normalize_corpus() {
    let yaml = include_str!("fixtures/normalize.yaml");
    let cases: Vec<NameCase> = serde_saphyr::from_str(yaml).expect("valid normalize.yaml");
    let mut report = Report(Vec::new());
    for case in &cases {
        let words: Vec<String> = head(&tokenize(&case.name))
            .iter()
            .map(|t| t.text.clone())
            .collect();
        report.check(&case.name, "tokens", words, Some(case.tokens.clone()));
    }
    report.finish("normalize.yaml", cases.len());
}

#[test]
fn movies_corpus() {
    run("movies.yaml", include_str!("fixtures/movies.yaml"));
}

#[test]
fn episodes_corpus() {
    run("episodes.yaml", include_str!("fixtures/episodes.yaml"));
}

#[test]
fn music_corpus() {
    run("music.yaml", include_str!("fixtures/music.yaml"));
}

#[test]
fn other_files_corpus() {
    run("other.yaml", include_str!("fixtures/other.yaml"));
}
