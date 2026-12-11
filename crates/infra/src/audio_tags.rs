//! `AudioTagReader` with `lofty`, through the source's `read_at`, so files on
//! a share are read like local ones (ARCHITECTURE §3, §4).

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;

use async_trait::async_trait;
use lofty::config::ParseOptions;
use lofty::file::TaggedFile;
use lofty::prelude::{Accessor, AudioFile, ItemKey, TaggedFileExt};
use lofty::probe::Probe;
use om_core::{AudioTagReader, AudioTags, EntryRef, SourceEntry, SourceError, SourceProvider};
use tokio::runtime::Handle;
use tokio::sync::Semaphore;

/// One `read_at` per block: tags sit at both ends of the file and lofty seeks
/// a lot, while each round trip costs about 40 ms on SMB (ADR-0004 rule 3).
const BLOCK: usize = 1024 * 1024;

pub struct LoftyTagReader {
    /// Bounds the blocking pool used by tag reading (ARCHITECTURE §3). The
    /// composition root shares it with local walks: `read_at` never takes one,
    /// so a tag read holding a permit cannot wait on another.
    permits: Arc<Semaphore>,
}

impl LoftyTagReader {
    pub fn new(permits: Arc<Semaphore>) -> Self {
        Self { permits }
    }
}

#[async_trait]
impl AudioTagReader for LoftyTagReader {
    async fn read(
        &self,
        provider: Arc<dyn SourceProvider>,
        entry: &SourceEntry,
    ) -> Result<AudioTags, SourceError> {
        // Invariant: the semaphore is never closed.
        let permit = self
            .permits
            .clone()
            .acquire_owned()
            .await
            .expect("tag semaphore is never closed");
        let mut reader = SourceReader {
            provider,
            entry: entry.entry.clone(),
            size: entry.size,
            pos: 0,
            block_start: 0,
            block: Vec::new(),
            failure: None,
            runtime: Handle::current(),
        };
        let task = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let parsed = Probe::new(&mut reader)
                .options(ParseOptions::new().read_cover_art(false))
                .guess_file_type()
                .ok()
                .and_then(|probe| probe.read().ok());
            match reader.failure {
                Some(failure) => Err(failure),
                None => Ok(parsed.map(|file| tags_of(&file)).unwrap_or_default()),
            }
        });
        // A panic inside the parser is a malformed file, not an outage: the
        // scan goes on with the folder fallback.
        task.await.unwrap_or_else(|_| Ok(AudioTags::default()))
    }
}

fn tags_of(file: &TaggedFile) -> AudioTags {
    let duration = file.properties().duration();
    let mut tags = AudioTags {
        duration_ms: u64::try_from(duration.as_millis())
            .ok()
            .filter(|&ms| ms > 0),
        ..AudioTags::default()
    };
    if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
        let text = |s: Option<&str>| {
            s.map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        tags.title = text(tag.title().as_deref());
        tags.artist = text(tag.artist().as_deref());
        tags.album = text(tag.album().as_deref());
        tags.album_artist = text(tag.get_string(ItemKey::AlbumArtist));
        tags.track = tag.track().filter(|&n| n > 0);
        tags.disc = tag.disk().filter(|&n| n > 0);
    }
    tags
}

/// Blocking `Read + Seek` over `SourceProvider::read_at`, for lofty. Runs on
/// the blocking pool, where waiting on the runtime is allowed.
struct SourceReader {
    provider: Arc<dyn SourceProvider>,
    entry: EntryRef,
    size: u64,
    pos: u64,
    block_start: u64,
    block: Vec<u8>,
    /// The first source error. lofty only sees an `io::Error`; this keeps the
    /// real cause so an outage is not mistaken for a malformed file (C6).
    failure: Option<SourceError>,
    runtime: Handle,
}

impl SourceReader {
    fn fill(&mut self) -> io::Result<()> {
        let start = self.pos - self.pos % BLOCK as u64;
        let len = usize::try_from(self.size - start).map_or(BLOCK, |left| left.min(BLOCK));
        let mut block = vec![0; len];
        let mut filled = 0;
        while filled < len {
            let read = self.runtime.block_on(self.provider.read_at(
                &self.entry,
                start + filled as u64,
                &mut block[filled..],
            ));
            match read {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) => {
                    let message = e.to_string();
                    self.failure.get_or_insert(e);
                    return Err(io::Error::other(message));
                }
            }
        }
        block.truncate(filled);
        self.block_start = start;
        self.block = block;
        Ok(())
    }
}

impl Read for SourceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.size || buf.is_empty() {
            return Ok(0);
        }
        let cached = self.block_start..self.block_start + self.block.len() as u64;
        if !cached.contains(&self.pos) {
            self.fill()?;
        }
        let offset = (self.pos - self.block_start) as usize;
        let n = buf.len().min(self.block.len().saturating_sub(offset));
        if n == 0 {
            // The file is shorter than listed (it changed since the scan).
            return Ok(0);
        }
        buf[..n].copy_from_slice(&self.block[offset..offset + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SourceReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(d) => self.size.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = target
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before start"))?;
        Ok(self.pos)
    }
}
