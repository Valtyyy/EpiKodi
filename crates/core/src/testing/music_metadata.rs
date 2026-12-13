//! In-memory `MusicMetadataProvider`: a programmable catalogue with a switch
//! for the failure modes the enrichment queue has to handle.

use std::sync::Mutex;

use async_trait::async_trait;

use crate::{
    CoverArt, MetadataError, MusicMetadataProvider, RecordingMatch, ReleaseDetails, ReleaseMatch,
};

#[derive(Default)]
struct State {
    releases: Vec<(ReleaseMatch, ReleaseDetails)>,
    recordings: Vec<RecordingMatch>,
    /// Keyed by release id, or by release group id for the group-level fallback.
    covers: Vec<(String, CoverArt)>,
    failure: Option<MetadataError>,
    calls: Vec<String>,
}

#[derive(Default)]
pub struct MemoryMusicMetadataProvider(Mutex<State>);

impl MemoryMusicMetadataProvider {
    pub fn add_release(&self, found: ReleaseMatch, details: ReleaseDetails) {
        self.0.lock().unwrap().releases.push((found, details));
    }

    pub fn add_recording(&self, recording: RecordingMatch) {
        self.0.lock().unwrap().recordings.push(recording);
    }

    /// `id` is a release id or a release group id.
    pub fn add_cover(&self, id: &str, cover: CoverArt) {
        self.0.lock().unwrap().covers.push((id.to_owned(), cover));
    }

    /// Every following call fails with `error` until `succeed` is called.
    pub fn fail_with(&self, error: MetadataError) {
        self.0.lock().unwrap().failure = Some(error);
    }

    pub fn succeed(&self) {
        self.0.lock().unwrap().failure = None;
    }

    /// One entry per call, e.g. `search_releases:Daft Punk:Discovery`.
    pub fn calls(&self) -> Vec<String> {
        self.0.lock().unwrap().calls.clone()
    }

    fn enter(&self, call: String) -> Result<std::sync::MutexGuard<'_, State>, MetadataError> {
        let mut state = self.0.lock().unwrap();
        state.calls.push(call);
        match state.failure.clone() {
            Some(error) => Err(error),
            None => Ok(state),
        }
    }
}

fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

#[async_trait]
impl MusicMetadataProvider for MemoryMusicMetadataProvider {
    async fn search_releases(
        &self,
        artist: &str,
        album: &str,
    ) -> Result<Vec<ReleaseMatch>, MetadataError> {
        let state = self.enter(format!("search_releases:{artist}:{album}"))?;
        Ok(state
            .releases
            .iter()
            .map(|(found, _)| found)
            .filter(|r| same(&r.artist.name, artist) && same(&r.title, album))
            .cloned()
            .collect())
    }

    async fn search_recordings(
        &self,
        artist: &str,
        title: &str,
    ) -> Result<Vec<RecordingMatch>, MetadataError> {
        let state = self.enter(format!("search_recordings:{artist}:{title}"))?;
        Ok(state
            .recordings
            .iter()
            .filter(|r| same(&r.artist.name, artist) && same(&r.title, title))
            .cloned()
            .collect())
    }

    async fn release(&self, release_id: &str) -> Result<ReleaseDetails, MetadataError> {
        let state = self.enter(format!("release:{release_id}"))?;
        state
            .releases
            .iter()
            .find(|(_, d)| d.release_id == release_id)
            .map(|(_, d)| d.clone())
            .ok_or(MetadataError::NotFound)
    }

    async fn cover_art(
        &self,
        release_id: &str,
        release_group_id: Option<&str>,
    ) -> Result<Option<CoverArt>, MetadataError> {
        let state = self.enter(format!("cover_art:{release_id}"))?;
        let by_id = |id: &str| state.covers.iter().find(|(k, _)| k == id);
        Ok(by_id(release_id)
            .or_else(|| release_group_id.and_then(by_id))
            .map(|(_, cover)| cover.clone()))
    }
}
