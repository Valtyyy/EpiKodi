//! Step 4 of recognition: a track is named by its tags first, then by the
//! `Artist/Album/` layout (the merge rules live in `AudioTags::or`).

use super::{Guess, Recognition, UNREADABLE};
use crate::{AudioTags, EntryRef};

const TAGGED: f64 = 0.95;
const FROM_LAYOUT: f64 = 0.70;
const TITLE_ONLY: f64 = 0.40;

pub(crate) fn recognize(entry: &EntryRef, tags: Option<&AudioTags>) -> Recognition {
    let tagged = tags.is_some_and(complete);
    let merged = tags
        .cloned()
        .unwrap_or_default()
        .or(AudioTags::from_path(entry));
    let confidence = if tagged {
        TAGGED
    } else if complete(&merged) {
        FROM_LAYOUT
    } else if merged.title.is_some() {
        TITLE_ONLY
    } else {
        UNREADABLE
    };
    Recognition {
        guess: Guess::Track(merged),
        confidence,
    }
}

/// Enough to look the track up: its title, who made it and on which album.
fn complete(tags: &AudioTags) -> bool {
    tags.title.is_some()
        && (tags.artist.is_some() || tags.album_artist.is_some())
        && tags.album.is_some()
}
