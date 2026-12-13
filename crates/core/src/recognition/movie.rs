//! Step 3 of recognition: movie title and year, from `Title (2004)` or
//! `Title.2004.1080p`, with the `Title (Year)/` folder as a fallback.

use super::normalize::{Token, head, render, tokenize};
use super::{Guess, Recognition, UNREADABLE, capped};

const YEAR_IN_PARENS: f64 = 0.90;
const BARE_YEAR: f64 = 0.80;
const YEAR_FROM_FOLDER: f64 = 0.80;
const NO_YEAR: f64 = 0.50;

/// Names that say nothing about the movie: the folder names it instead.
const GENERIC_NAMES: &[&str] = &["movie", "film", "video", "main", "feature"];

/// A release year is at most next year: films are announced ahead.
pub(crate) fn recognize(stem: &str, folders: &[&str], current_year: u16) -> Recognition {
    let latest = current_year.saturating_add(1);
    let tokens = tokenize(stem);
    let (title, found) = title_and_year(head(&tokens), latest);
    if let Some((year, in_parens)) = found {
        let confidence = if in_parens { YEAR_IN_PARENS } else { BARE_YEAR };
        return movie(title, Some(year), confidence);
    }

    // `Inception (2010)/movie.mkv` or `Inception (2010)/Inception.mkv`. Only a
    // folder with a year names a movie: `Films/` is a category, and
    // `Nolan (2020)/Memento.mkv` a collection, which does not name the file.
    if let Some(parent) = folders.last()
        && let (folder_title, Some((year, _))) = title_and_year(head(&tokenize(parent)), latest)
    {
        let generic = title.is_empty()
            || title.eq_ignore_ascii_case(&folder_title)
            || GENERIC_NAMES.contains(&title.to_lowercase().as_str());
        if generic {
            return movie(folder_title, Some(year), YEAR_FROM_FOLDER);
        }
    }

    if title.is_empty() {
        // Nothing but markers (`[1080p].mkv`): the raw name, to be checked.
        return movie(stem.trim().to_owned(), None, UNREADABLE);
    }
    movie(title, None, NO_YEAR)
}

fn movie(title: String, year: Option<u16>, confidence: f64) -> Recognition {
    let confidence = capped(&title, confidence);
    Recognition {
        guess: Guess::Movie { title, year },
        confidence,
    }
}

/// The release year is the last one written after the title, in parentheses
/// first: `2001.A.Space.Odyssey.1968` is from 1968, `Blade Runner 2049 (2017)`
/// from 2017. A year with nothing before it is the title (`1917`), and so is
/// a year after `latest` (`Blade.Runner.2049.1080p`).
fn title_and_year(tokens: &[Token], latest: u16) -> (String, Option<(u16, bool)>) {
    let has_title_before = |i: usize| tokens[..i].iter().any(|t| !t.is_dash());
    let release = |t: &Token| t.year().is_some_and(|year| year <= latest);
    let at = tokens
        .iter()
        .enumerate()
        .rev()
        .find(|(i, t)| t.in_parens && release(t) && has_title_before(*i))
        .or_else(|| {
            tokens
                .iter()
                .enumerate()
                .rev()
                .find(|(i, t)| release(t) && has_title_before(*i))
        });
    match at {
        Some((i, token)) => (
            render(&tokens[..i]),
            token.year().map(|year| (year, token.in_parens)),
        ),
        None => (render(tokens), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guess(stem: &str, folders: &[&str]) -> (String, Option<u16>, f64) {
        match recognize(stem, folders, 2026) {
            Recognition {
                guess: Guess::Movie { title, year },
                confidence,
            } => (title, year, confidence),
            other => panic!("not a movie: {other:?}"),
        }
    }

    #[test]
    fn takes_the_last_year_after_the_title() {
        assert_eq!(
            guess("2001.A.Space.Odyssey.1968.1080p", &[]).0,
            "2001 A Space Odyssey"
        );
        assert_eq!(guess("1917 (2019)", &[]).1, Some(2019));
        assert_eq!(guess("1917", &[]), ("1917".into(), None, NO_YEAR));
    }

    #[test]
    fn a_year_after_next_year_is_part_of_the_title() {
        assert_eq!(
            guess("Blade.Runner.2049.1080p", &[]),
            ("Blade Runner 2049".into(), None, NO_YEAR)
        );
        assert_eq!(guess("Avatar.4.2027", &[]).1, Some(2027));
        assert_eq!(guess("Avatar.5.2028", &[]).1, None);
    }

    #[test]
    fn a_collection_folder_does_not_rename_the_file() {
        assert_eq!(
            guess("Memento", &["Nolan (2020)"]),
            ("Memento".into(), None, NO_YEAR)
        );
        assert_eq!(
            guess("movie", &["Inception (2010)"]),
            ("Inception".into(), Some(2010), YEAR_FROM_FOLDER)
        );
    }

    #[test]
    fn a_name_without_words_is_to_be_checked() {
        let (title, _, confidence) = guess("[1080p]", &[]);
        assert_eq!(title, "[1080p]");
        assert_eq!(confidence, UNREADABLE);
    }
}
