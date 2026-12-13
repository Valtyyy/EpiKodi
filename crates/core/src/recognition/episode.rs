//! Step 2 of recognition: series episodes, from `S01E02`, `1x02`, or a season
//! folder (`Saison 1/Episode 2`).

use std::ops::RangeInclusive;

use super::normalize::{
    Token, head, is_category_folder, render, split_trailing_year, tokenize, year,
};
use super::{Guess, Recognition, capped};

const SXXEYY: f64 = 0.95;
const NXNN: f64 = 0.85;
const SEASON_FOLDER: f64 = 0.75;
/// The show name came from a folder rather than from the file itself.
const SHOW_FROM_FOLDER: f64 = 0.10;

struct Marker {
    /// Index of the first token of the marker, and how many tokens it spans.
    at: usize,
    len: usize,
    season: u32,
    episode: u32,
    episode_end: Option<u32>,
    confidence: f64,
}

/// `None` if neither the name nor the parent folder says it is an episode.
pub(crate) fn recognize(stem: &str, folders: &[&str]) -> Option<Recognition> {
    let tokens = tokenize(stem);
    let parent_season = folders.last().and_then(|parent| season_folder(parent));
    let (marker, show_folders) = match find_marker(&tokens, parent_season.is_some()) {
        Some(marker) => (marker, folders),
        None => {
            let (_, above) = folders.split_last()?;
            (episode_in_season(&tokens, parent_season?)?, above)
        }
    };

    let (show, year) = show_name(head(&tokens[..marker.at]));
    let (show, year, confidence) = if show.is_empty() {
        let (show, year) = show_from_folders(show_folders);
        (show, year, marker.confidence - SHOW_FROM_FOLDER)
    } else {
        (show, year, marker.confidence)
    };
    let title = render(head(&tokens[marker.at + marker.len..]));
    let confidence = capped(&show, confidence);
    Some(Recognition {
        guess: Guess::Episode {
            show,
            season: marker.season,
            episode: marker.episode,
            episode_end: marker.episode_end,
            title: (!title.is_empty()).then_some(title),
            year,
        },
        confidence,
    })
}

/// Whether the token is an episode number on its own (`S01E02`, `1x02`).
pub(crate) fn is_episode_number(word: &str) -> bool {
    sxxeyy(word).is_some() || nxnn(word).is_some()
}

/// `1x02` is only an episode after a show name or inside a season folder:
/// `10x10.2018` is a movie.
fn find_marker(tokens: &[Token], in_season_folder: bool) -> Option<Marker> {
    tokens.iter().enumerate().find_map(|(at, token)| {
        let lower = token.text.to_lowercase();
        if let Some((season, episode, episode_end)) = sxxeyy(&lower) {
            return Some(Marker {
                at,
                len: 1,
                season,
                episode,
                episode_end,
                confidence: SXXEYY,
            });
        }
        if let Some((season, episode)) = nxnn(&lower)
            && (in_season_folder || !render(head(&tokens[..at])).is_empty())
        {
            return Some(Marker {
                at,
                len: 1,
                season,
                episode,
                episode_end: None,
                confidence: NXNN,
            });
        }
        // `S01 E02`, written as two words.
        let season = exact_season(lower.strip_prefix('s')?)?;
        let next = tokens.get(at + 1)?.text.to_lowercase();
        let episode = exact_number(next.strip_prefix('e')?, 1..=3)?;
        Some(Marker {
            at,
            len: 2,
            season,
            episode,
            episode_end: None,
            confidence: SXXEYY,
        })
    })
}

/// `s01e02`, `s1e2`, `s2016e05` (seasons numbered by year), and a double
/// episode `s01e02e03`, `s01e02-e03` or `s01e02-03`. A second number that
/// does not follow the first (`s01e05e03`) is ignored, as is a release group
/// glued with a dash (`s01e02-grp`).
fn sxxeyy(word: &str) -> Option<(u32, u32, Option<u32>)> {
    let (season, rest) = season_number(word.strip_prefix('s')?)?;
    let (episode, rest) = number(rest.strip_prefix('e')?, 1..=3)?;
    if rest.is_empty() {
        return Some((season, episode, None));
    }
    let (second, dashed) = match rest.strip_prefix('-') {
        Some(after) => (after.strip_prefix('e').unwrap_or(after), true),
        None => (rest.strip_prefix('e')?, false),
    };
    match number(second, 1..=3) {
        Some((end, "")) => Some((season, episode, (end > episode).then_some(end))),
        _ if dashed => Some((season, episode, None)),
        _ => None,
    }
}

/// `1x02`. The season has at most two digits, so a frame size (`1920x1080`)
/// is never an episode.
fn nxnn(word: &str) -> Option<(u32, u32)> {
    let (season, rest) = number(word, 1..=2)?;
    let episode = exact_number(rest.strip_prefix('x')?, 2..=3)?;
    Some((season, episode))
}

/// `Saison 1`, `Season 03`, `S01`, followed by nothing but a year or words
/// in parentheses (`Season 1 (2005)`) or markers (`Saison 2 VOSTFR`).
fn season_folder(name: &str) -> Option<u32> {
    let tokens = tokenize(name);
    let words: Vec<&Token> = head(&tokens).iter().filter(|t| !t.is_dash()).collect();
    let extra = |rest: &[&Token]| rest.iter().all(|t| t.in_parens || t.year().is_some());
    match words.as_slice() {
        [word, n, rest @ ..]
            if matches!(word.text.to_lowercase().as_str(), "saison" | "season") && extra(rest) =>
        {
            exact_season(&n.text)
        }
        [word, rest @ ..] if extra(rest) => {
            let word = word.text.to_lowercase();
            ["saison", "season", "s"]
                .iter()
                .find_map(|prefix| exact_season(word.strip_prefix(prefix)?))
        }
        _ => None,
    }
}

/// Inside a season folder: `Episode 2`, `Épisode 2`, `E02`, `Ep02`, or a
/// leading number (`02 - Title`).
fn episode_in_season(tokens: &[Token], season: u32) -> Option<Marker> {
    let words: Vec<String> = tokens.iter().map(|t| t.text.to_lowercase()).collect();
    let found = words.iter().enumerate().find_map(|(at, word)| {
        if matches!(word.as_str(), "episode" | "épisode" | "ep") {
            let episode = exact_number(words.get(at + 1)?, 1..=3)?;
            return Some((at, 2, episode));
        }
        ["episode", "épisode", "ep", "e"]
            .iter()
            .find_map(|prefix| exact_number(word.strip_prefix(prefix)?, 1..=3))
            .map(|episode| (at, 1, episode))
    });
    let (at, len, episode) = found.or_else(|| {
        let episode = exact_number(words.first()?, 1..=3)?;
        Some((0, 1, episode))
    })?;
    Some(Marker {
        at,
        len,
        season,
        episode,
        episode_end: None,
        confidence: SEASON_FOLDER,
    })
}

fn show_name(tokens: &[Token]) -> (String, Option<u16>) {
    let (show, year) = split_trailing_year(tokens);
    (render(show), year)
}

/// The nearest folder that is not a season folder (`Kaamelott/Saison 1/`).
fn show_from_folders(folders: &[&str]) -> (String, Option<u16>) {
    folders
        .iter()
        .rev()
        .filter(|folder| season_folder(folder).is_none() && !is_category_folder(folder))
        .map(|folder| show_name(head(&tokenize(folder))))
        .find(|(show, _)| !show.is_empty())
        .unwrap_or_default()
}

fn number(s: &str, digits: RangeInclusive<usize>) -> Option<(u32, &str)> {
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    if !digits.contains(&n) {
        return None;
    }
    Some((s[..n].parse().ok()?, &s[n..]))
}

/// One or two digits, or a year (`S2016E05`). Never three: `s100` is no season.
fn season_number(s: &str) -> Option<(u32, &str)> {
    let (season, rest) = number(s, 1..=4)?;
    let digits = s.len() - rest.len();
    (digits <= 2 || year(&s[..digits]).is_some()).then_some((season, rest))
}

fn exact_season(s: &str) -> Option<u32> {
    season_number(s)
        .filter(|(_, rest)| rest.is_empty())
        .map(|(n, _)| n)
}

fn exact_number(s: &str, digits: RangeInclusive<usize>) -> Option<u32> {
    number(s, digits)
        .filter(|(_, rest)| rest.is_empty())
        .map(|(n, _)| n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_usual_markers() {
        assert_eq!(sxxeyy("s01e02"), Some((1, 2, None)));
        assert_eq!(sxxeyy("s1e2"), Some((1, 2, None)));
        assert_eq!(sxxeyy("s01e01e02"), Some((1, 1, Some(2))));
        assert_eq!(sxxeyy("s01e01-e02"), Some((1, 1, Some(2))));
        assert_eq!(sxxeyy("s01e01-02"), Some((1, 1, Some(2))));
        assert_eq!(sxxeyy("s01e02-ctu"), Some((1, 2, None)));
        assert_eq!(sxxeyy("s01e05e03"), Some((1, 5, None)));
        assert_eq!(sxxeyy("s2016e05"), Some((2016, 5, None)));
        assert_eq!(sxxeyy("s100e05"), None);
        assert_eq!(sxxeyy("s01e02x"), None);
        assert_eq!(sxxeyy("s.w.a.t."), None);
        assert_eq!(nxnn("1x02"), Some((1, 2)));
        assert_eq!(nxnn("12x103"), Some((12, 103)));
        assert_eq!(nxnn("1920x1080"), None);
        assert_eq!(nxnn("1x2"), None);
    }

    #[test]
    fn reads_season_folders() {
        assert_eq!(season_folder("Saison 1"), Some(1));
        assert_eq!(season_folder("Season 03"), Some(3));
        assert_eq!(season_folder("S02"), Some(2));
        assert_eq!(season_folder("Season2"), Some(2));
        assert_eq!(season_folder("Season 1 (2005)"), Some(1));
        assert_eq!(season_folder("Saison 2 VOSTFR"), Some(2));
        assert_eq!(season_folder("Saison 2005"), Some(2005));
        assert_eq!(season_folder("Season 1 Part 2"), None);
        assert_eq!(season_folder("Seasons"), None);
        assert_eq!(season_folder("Kaamelott"), None);
    }

    #[test]
    fn needs_a_marker_or_a_season_folder() {
        assert!(recognize("Inception 2010", &["Films"]).is_none());
        assert!(recognize("Episode 2", &["Kaamelott"]).is_none());
        assert!(recognize("Episode 2", &["Kaamelott", "Saison 1"]).is_some());
        assert!(recognize("10x10 2018", &["Films"]).is_none());
        assert!(recognize("3x10", &["Friends", "S03"]).is_some());
    }
}
