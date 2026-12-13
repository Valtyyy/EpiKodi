//! Step 1 of recognition: turns a release name into words, and tells the
//! words of a title from the technical markers that follow it.

use super::episode;

/// One word of a name, as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Token {
    pub text: String,
    /// Written inside `( )`: a year there is a release year, never part of a title.
    pub in_parens: bool,
    /// Quality, codec, source, language or edition marker, decided with the
    /// words around it (see `mark`).
    pub marker: bool,
}

impl Token {
    /// A year between 1900 and 2099, written with four digits. Whether it is
    /// a release year or a title word (`Blade Runner 2049`) is the caller's call.
    pub fn year(&self) -> Option<u16> {
        year(&self.text)
    }

    /// A lone dash, as in `Title - 1x02 - Episode`: it separates, it is not a word.
    pub fn is_dash(&self) -> bool {
        !self.text.is_empty() && self.text.chars().all(|c| matches!(c, '-' | '–' | '—'))
    }
}

pub(crate) fn year(text: &str) -> Option<u16> {
    if text.len() != 4 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|y| (1900..=2099).contains(y))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MarkerWord {
    /// Never a title word: `1080p`, `x264`, `BluRay`.
    Strong,
    /// Also a title word (`The French Dispatch`, `The Multi Show`): a marker
    /// only after a year or an episode number, or right before another marker.
    Weak,
}

/// A trailing release group (`x264-CTU`) does not hide the marker.
fn marker_word(text: &str) -> Option<MarkerWord> {
    let lower = text.to_lowercase();
    classify(&lower).or_else(|| lower.split_once('-').and_then(|(head, _)| classify(head)))
}

/// Left out entirely: `web` (`Charlotte's Web`), `limited` and `internal`.
const STRONG_MARKERS: &[&str] = &[
    "4k",
    "uhd",
    "x264",
    "x265",
    "h264",
    "h265",
    "hevc",
    "avc",
    "av1",
    "xvid",
    "divx",
    "10bit",
    "8bit",
    "hdr",
    "hdr10",
    "hdr10+",
    "bluray",
    "blu-ray",
    "bdrip",
    "brrip",
    "bdremux",
    "remux",
    "webrip",
    "web-dl",
    "webdl",
    "hdtv",
    "pdtv",
    "dvdrip",
    "dvdscr",
    "hdrip",
    "hdcam",
    "aac",
    "ac3",
    "eac3",
    "ddp",
    "dts",
    "dts-hd",
    "truehd",
    "atmos",
    "flac",
    "truefrench",
    "subfrench",
    "vff",
    "vfq",
    "vfi",
    "vf",
    "vf2",
    "vostfr",
    "vost",
    "repack",
];

const WEAK_MARKERS: &[&str] = &[
    "french",
    "multi",
    "proper",
    "extended",
    "unrated",
    "remastered",
    "imax",
    "dvd",
    "dv",
];

/// Audio formats followed by their channels: `ddp5` (from `DDP5.1`), `aac2`.
const AUDIO_PREFIXES: &[&str] = &["aac", "ac3", "eac3", "ddp", "dd", "dts", "truehd"];

fn classify(word: &str) -> Option<MarkerWord> {
    let audio = AUDIO_PREFIXES.iter().any(|prefix| {
        word.strip_prefix(prefix)
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
    });
    if STRONG_MARKERS.contains(&word) || is_resolution(word) || audio {
        Some(MarkerWord::Strong)
    } else if WEAK_MARKERS.contains(&word) {
        Some(MarkerWord::Weak)
    } else {
        None
    }
}

/// `1080p`, `2160p`, `1080i`, or a frame size such as `1920x1080`.
fn is_resolution(word: &str) -> bool {
    if let Some(lines) = word.strip_suffix(['p', 'i']) {
        return matches!(
            lines,
            "360" | "480" | "576" | "720" | "1080" | "1440" | "2160" | "4320"
        );
    }
    word.split_once('x').is_some_and(|(w, h)| {
        [w, h]
            .iter()
            .all(|n| (3..=4).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// Library folders that group media by type. They never name a show, an
/// artist or an album (`Séries/S01E02.mkv`, `Musique/Album/01.mp3`).
const CATEGORY_FOLDERS: &[&str] = &[
    "anime",
    "animes",
    "audio",
    "documentaires",
    "documentaries",
    "film",
    "films",
    "media",
    "medias",
    "médias",
    "movie",
    "movies",
    "music",
    "musique",
    "musiques",
    "series",
    "serie",
    "séries",
    "série",
    "shows",
    "tv",
    "tv shows",
    "séries tv",
    "series tv",
    "video",
    "videos",
    "vidéo",
    "vidéos",
];

pub(crate) fn is_category_folder(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    CATEGORY_FOLDERS.contains(&name.as_str())
}

/// File name without its extension. A name that starts with a dot has none.
pub(crate) fn stem(file: &str) -> &str {
    match file.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => file,
    }
}

/// Splits a name on spaces, `_`, `.` and parentheses. `[ ]` and `{ }` blocks
/// are dropped: they hold release groups and qualities, never a title.
pub(crate) fn tokenize(name: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chunk = String::new();
    let mut parens = 0usize;
    let mut skipped = 0usize;
    for c in name.chars() {
        match c {
            '[' | '{' => {
                flush(&mut chunk, parens > 0, &mut tokens);
                skipped += 1;
            }
            ']' | '}' => skipped = skipped.saturating_sub(1),
            _ if skipped > 0 => {}
            '(' => {
                flush(&mut chunk, parens > 0, &mut tokens);
                parens += 1;
            }
            ')' => {
                flush(&mut chunk, parens > 0, &mut tokens);
                parens = parens.saturating_sub(1);
            }
            c if c.is_whitespace() || c == '_' => flush(&mut chunk, parens > 0, &mut tokens),
            c => chunk.push(c),
        }
    }
    flush(&mut chunk, parens > 0, &mut tokens);
    mark(&mut tokens);
    tokens
}

/// Decides which words are markers. A weak one counts after a year that
/// follows a title (`Le.Destin.2001.FRENCH`), after an episode number
/// (`Show.S01E01.FRENCH`), or right before another marker (`Movie.FRENCH.1080p`).
fn mark(tokens: &mut [Token]) {
    let words: Vec<Option<MarkerWord>> = tokens.iter().map(|t| marker_word(&t.text)).collect();
    let mut after_number = Vec::with_capacity(tokens.len());
    let mut seen = false;
    for (i, token) in tokens.iter().enumerate() {
        after_number.push(seen);
        seen |= (i > 0 && token.year().is_some())
            || episode::is_episode_number(&token.text.to_lowercase());
    }
    let mut next_is_marker = false;
    for i in (0..tokens.len()).rev() {
        if tokens[i].is_dash() {
            continue;
        }
        tokens[i].marker = match words[i] {
            Some(MarkerWord::Strong) => true,
            Some(MarkerWord::Weak) => after_number[i] || next_is_marker,
            None => false,
        };
        next_is_marker = tokens[i].marker;
    }
}

/// Splits one chunk on its dots. Single letters in a row are an acronym and
/// stay together (`S.W.A.T.`); `H.264` is one codec, not two words.
fn flush(chunk: &mut String, in_parens: bool, tokens: &mut Vec<Token>) {
    let pieces: Vec<&str> = chunk.split('.').filter(|p| !p.is_empty()).collect();
    let mut i = 0;
    while i < pieces.len() {
        let letters = pieces[i..].iter().take_while(|p| is_letter(p)).count();
        let (text, used) = if letters >= 2 {
            let acronym = pieces[i..i + letters]
                .iter()
                .map(|p| format!("{p}."))
                .collect();
            (acronym, letters)
        } else if matches!(pieces[i], "h" | "H" | "x" | "X")
            && pieces.get(i + 1).is_some_and(|n| {
                matches!(n.get(..3), Some("264" | "265"))
                    && matches!(n.as_bytes().get(3), None | Some(b'-'))
            })
        {
            (format!("{}{}", pieces[i], pieces[i + 1]), 2)
        } else {
            (pieces[i].to_owned(), 1)
        };
        tokens.push(Token {
            text,
            in_parens,
            marker: false,
        });
        i += used;
    }
    chunk.clear();
}

fn is_letter(piece: &str) -> bool {
    let mut chars = piece.chars();
    matches!((chars.next(), chars.next()), (Some(c), None) if c.is_alphabetic())
}

/// Index of the first marker, or the length: everything from it on is technical.
pub(crate) fn first_marker(tokens: &[Token]) -> usize {
    tokens.iter().position(|t| t.marker).unwrap_or(tokens.len())
}

/// The words before the first marker.
pub(crate) fn head(tokens: &[Token]) -> &[Token] {
    &tokens[..first_marker(tokens)]
}

/// Joins words with spaces, without the dashes at either end.
pub(crate) fn render(tokens: &[Token]) -> String {
    let start = tokens
        .iter()
        .position(|t| !t.is_dash())
        .unwrap_or(tokens.len());
    let end = tokens
        .iter()
        .rposition(|t| !t.is_dash())
        .map_or(start, |i| i + 1);
    tokens[start..end]
        .iter()
        .map(|t| t.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A trailing year that follows other words: `Doctor Who 2005` → (`Doctor Who`, 2005).
/// A name made of a year only (`1883`) keeps it as its title.
pub(crate) fn split_trailing_year(tokens: &[Token]) -> (&[Token], Option<u16>) {
    let Some(last) = tokens.iter().rposition(|t| !t.is_dash()) else {
        return (tokens, None);
    };
    match tokens[last].year() {
        Some(year) if tokens[..last].iter().any(|t| !t.is_dash()) => (&tokens[..last], Some(year)),
        _ => (tokens, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(name: &str) -> Vec<String> {
        head(&tokenize(name))
            .iter()
            .map(|t| t.text.clone())
            .collect()
    }

    #[test]
    fn cuts_at_the_first_marker() {
        assert_eq!(
            words("The.Office.US.S02E01.720p.HDTV.x264-CTU"),
            ["The", "Office", "US", "S02E01"]
        );
        assert_eq!(words("Movie.2010.H.264"), ["Movie", "2010"]);
        assert_eq!(words("Film.1920x1080"), ["Film"]);
    }

    #[test]
    fn a_weak_marker_needs_a_number_or_a_marker_next_to_it() {
        assert_eq!(
            words("The.French.Dispatch.2021.1080p"),
            ["The", "French", "Dispatch", "2021"]
        );
        assert_eq!(
            words("Le.Destin.2001.FRENCH.Extended"),
            ["Le", "Destin", "2001"]
        );
        assert_eq!(words("Show.S01E01.MULTi.Pilot"), ["Show", "S01E01"]);
        assert_eq!(words("Movie.FRENCH.1080p"), ["Movie"]);
        assert_eq!(words("1917.Extended"), ["1917", "Extended"]);
    }

    #[test]
    fn drops_brackets_and_keeps_parentheses() {
        let tokens = tokenize("[YTS.MX] Inception (2010) [1080p]");
        assert_eq!(render(&tokens), "Inception 2010");
        assert!(tokens[1].in_parens);
        assert!(!tokens[0].in_parens);
    }

    #[test]
    fn keeps_acronyms_hyphens_and_accents() {
        assert_eq!(words("S.W.A.T.2017"), ["S.W.A.T.", "2017"]);
        assert_eq!(words("2001.A.Space"), ["2001", "A", "Space"]);
        assert_eq!(words("Spider-Man_été"), ["Spider-Man", "été"]);
    }

    #[test]
    fn a_year_alone_is_a_title() {
        let tokens = tokenize("1883");
        assert_eq!(split_trailing_year(&tokens).1, None);
        let tokens = tokenize("Doctor Who (2005) -");
        let (show, year) = split_trailing_year(&tokens);
        assert_eq!((render(show).as_str(), year), ("Doctor Who", Some(2005)));
    }

    #[test]
    fn strips_the_extension_only() {
        assert_eq!(stem("a.b.mkv"), "a.b");
        assert_eq!(stem(".hidden"), ".hidden");
        assert_eq!(stem("none"), "none");
    }
}
