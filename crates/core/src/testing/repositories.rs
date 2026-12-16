//! In-memory repositories sharing one state, so that cascades between
//! "tables" behave as in SQLite. Checked against the SQLite implementation by
//! the [`super::contract`] suite.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::MemorySettingsRepository;
use super::library::{
    Library, LibraryDb, Queue, album_detail, album_page, artist_page, movie_page, season_episodes,
    series_detail, series_page,
};
use crate::repository::{conflict, not_found};
use crate::{
    AlbumDetailView, AlbumQuery, AlbumView, AppError, ArtistQuery, ArtistView, AudioTags, Clock,
    DeviceRepository, EpisodeView, ExtensionRecord, ExtensionRepository, ExtensionStatus,
    MediaFile, MediaItem, MediaRepository, MovieQuery, MovieRow, NewDevice, NewExtension,
    NewMediaFile, NewMediaItem, NewSource, Page, PairedDevice, PlaybackProgress,
    ProgressRepository, Repositories, SeriesDetailView, SeriesQuery, SeriesView, Source,
    SourceKind, SourceRepository, SourceUpdate,
};

#[derive(Default, Clone)]
pub(super) struct Db {
    sources: BTreeMap<String, Source>,
    pub(super) files: BTreeMap<String, MediaFile>,
    audio_tags: BTreeMap<String, AudioTags>,
    pub(super) items: BTreeMap<String, MediaItem>,
    progress: BTreeMap<String, PlaybackProgress>,
    devices: BTreeMap<String, PairedDevice>,
    extensions: BTreeMap<String, ExtensionRecord>,
    /// Works, their parents, metadata and the enrichment queue.
    pub(super) library: LibraryDb,
}

impl Db {
    fn delete_source(&mut self, id: &str) {
        self.sources.remove(id);
        self.files.retain(|_, f| f.source_id != id);
        self.drop_orphan_tags();
    }

    /// `ON DELETE CASCADE` of `audio_tags.file_id`.
    fn drop_orphan_tags(&mut self) {
        let files = &self.files;
        self.audio_tags.retain(|id, _| files.contains_key(id));
    }
}

pub(super) struct Shared {
    db: Mutex<Db>,
    settings: Arc<MemorySettingsRepository>,
    clock: Arc<dyn Clock>,
    fail_writes: AtomicBool,
}

impl Shared {
    pub(super) fn read<T>(&self, f: impl FnOnce(&Db) -> T) -> T {
        f(&self.db.lock().unwrap())
    }

    /// Runs `f` on a copy and keeps it only on success: a failed write leaves
    /// nothing behind, like a rolled-back transaction.
    pub(super) fn write<T>(
        &self,
        f: impl FnOnce(&mut Db, u64) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        if self.fail_writes.load(Ordering::SeqCst) {
            return Err(AppError::new(
                crate::repository::STORAGE,
                "Écriture impossible (simulée).",
            ));
        }
        let mut db = self.db.lock().unwrap();
        let mut next = db.clone();
        let value = f(&mut next, self.clock.now_ms())?;
        *db = next;
        Ok(value)
    }
}

/// Builds the in-memory [`Repositories`]. Clones share the same state.
#[derive(Clone)]
pub struct MemoryRepositories(Arc<Shared>);

impl MemoryRepositories {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self(Arc::new(Shared {
            db: Mutex::default(),
            settings: Arc::default(),
            clock,
            fail_writes: AtomicBool::new(false),
        }))
    }

    /// Makes every write of the repositories fail with `storage`.
    pub fn set_fail_writes(&self, fail: bool) {
        self.0.fail_writes.store(fail, Ordering::SeqCst);
        self.0.settings.set_fail_writes(fail);
    }

    pub fn repositories(&self) -> Repositories {
        Repositories {
            settings: self.0.settings.clone(),
            sources: Arc::new(Sources(self.0.clone())),
            media: Arc::new(Media(self.0.clone())),
            library: Arc::new(Library(self.0.clone())),
            enrichment: Arc::new(Queue(self.0.clone())),
            progress: Arc::new(Progress(self.0.clone())),
            devices: Arc::new(Devices(self.0.clone())),
            extensions: Arc::new(Extensions(self.0.clone())),
        }
    }
}

struct Sources(Arc<Shared>);
struct Media(Arc<Shared>);
struct Progress(Arc<Shared>);
struct Devices(Arc<Shared>);
struct Extensions(Arc<Shared>);

fn source_mut<'a>(db: &'a mut Db, id: &str) -> Result<&'a mut Source, AppError> {
    db.sources
        .get_mut(id)
        .ok_or_else(|| not_found("Source", id))
}

#[async_trait]
impl SourceRepository for Sources {
    async fn list(&self) -> Result<Vec<Source>, AppError> {
        let mut all: Vec<_> = self.0.read(|db| db.sources.values().cloned().collect());
        all.sort_by(|a: &Source, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        Ok(all)
    }

    async fn get(&self, id: &str) -> Result<Option<Source>, AppError> {
        Ok(self.0.read(|db| db.sources.get(id).cloned()))
    }

    async fn insert(&self, source: NewSource) -> Result<Source, AppError> {
        self.0.write(|db, now| {
            if db.sources.contains_key(&source.id) {
                return Err(conflict("Source", &source.id));
            }
            if let SourceKind::Extension { extension_id } = &source.kind
                && !db.extensions.contains_key(extension_id)
            {
                return Err(not_found("Extension", extension_id));
            }
            let row = Source {
                id: source.id,
                kind: source.kind,
                name: source.name,
                location: source.location,
                credential_ref: source.credential_ref,
                current_generation: 0,
                created_at_ms: now,
                last_scan_at_ms: None,
            };
            db.sources.insert(row.id.clone(), row.clone());
            Ok(row)
        })
    }

    async fn update(&self, id: &str, update: SourceUpdate) -> Result<Source, AppError> {
        self.0.write(|db, _| {
            let row = source_mut(db, id)?;
            row.name = update.name;
            row.location = update.location;
            row.credential_ref = update.credential_ref;
            Ok(row.clone())
        })
    }

    async fn delete(&self, id: &str) -> Result<(), AppError> {
        self.0.write(|db, _| {
            source_mut(db, id)?;
            db.delete_source(id);
            Ok(())
        })
    }

    async fn begin_generation(&self, id: &str, base: u64) -> Result<u64, AppError> {
        self.0.write(|db, _| {
            let row = source_mut(db, id)?;
            if row.current_generation != base {
                return Err(conflict("Source", id));
            }
            row.current_generation += 1;
            Ok(row.current_generation)
        })
    }

    async fn mark_scanned(&self, id: &str) -> Result<(), AppError> {
        self.0.write(|db, now| {
            source_mut(db, id)?.last_scan_at_ms = Some(now);
            Ok(())
        })
    }
}

#[async_trait]
impl MediaRepository for Media {
    async fn list_files(&self, source_id: &str) -> Result<Vec<MediaFile>, AppError> {
        let mut files: Vec<_> = self.0.read(|db| {
            db.files
                .values()
                .filter(|f| f.source_id == source_id)
                .map(|f| MediaFile {
                    has_audio_tags: db.audio_tags.contains_key(&f.id),
                    ..f.clone()
                })
                .collect()
        });
        files.sort_by(|a: &MediaFile, b| a.rel_path.cmp(&b.rel_path));
        Ok(files)
    }

    async fn list_item_files(&self, item_id: &str) -> Result<Vec<MediaFile>, AppError> {
        let mut files: Vec<_> = self.0.read(|db| {
            db.files
                .values()
                .filter(|f| f.media_item_id.as_deref() == Some(item_id))
                .map(|f| MediaFile {
                    has_audio_tags: db.audio_tags.contains_key(&f.id),
                    ..f.clone()
                })
                .collect()
        });
        files.sort_by(|a: &MediaFile, b| {
            (&a.source_id, &a.rel_path).cmp(&(&b.source_id, &b.rel_path))
        });
        Ok(files)
    }

    async fn upsert_files(
        &self,
        source_id: &str,
        generation: u64,
        files: &[NewMediaFile],
    ) -> Result<(), AppError> {
        self.0.write(|db, _| {
            if !db.sources.contains_key(source_id) {
                return Err(not_found("Source", source_id));
            }
            for file in files {
                let existing = db
                    .files
                    .values_mut()
                    .find(|f| f.source_id == source_id && f.rel_path == file.rel_path);
                let id = if let Some(row) = existing {
                    let changed = row.size != file.size || row.mtime_ms != file.mtime_ms;
                    row.size = file.size;
                    row.mtime_ms = file.mtime_ms;
                    row.generation = generation;
                    row.missing_since_ms = None;
                    let id = row.id.clone();
                    if changed {
                        db.audio_tags.remove(&id);
                    }
                    id
                } else if db.files.contains_key(&file.id) {
                    return Err(conflict("Fichier", &file.id));
                } else {
                    db.files.insert(
                        file.id.clone(),
                        MediaFile {
                            id: file.id.clone(),
                            source_id: source_id.to_owned(),
                            media_item_id: None,
                            rel_path: file.rel_path.clone(),
                            size: file.size,
                            mtime_ms: file.mtime_ms,
                            generation,
                            missing_since_ms: None,
                            has_audio_tags: false,
                        },
                    );
                    file.id.clone()
                };
                if let Some(tags) = &file.audio_tags {
                    db.audio_tags.insert(id, tags.clone());
                }
            }
            Ok(())
        })
    }

    async fn mark_missing(&self, source_id: &str, file_ids: &[String]) -> Result<u64, AppError> {
        self.0.write(|db, now| {
            let mut count = 0;
            for id in file_ids {
                if let Some(f) = db.files.get_mut(id)
                    && f.source_id == source_id
                    && f.missing_since_ms.is_none()
                {
                    f.missing_since_ms = Some(now);
                    count += 1;
                }
            }
            Ok(count)
        })
    }

    async fn purge_missing(&self, source_id: &str, cutoff_ms: u64) -> Result<u64, AppError> {
        self.0.write(|db, _| {
            let before = db.files.len();
            db.files.retain(|_, f| {
                f.source_id != source_id || f.missing_since_ms.is_none_or(|since| since > cutoff_ms)
            });
            db.drop_orphan_tags();
            Ok((before - db.files.len()) as u64)
        })
    }

    async fn audio_tags(&self, file_id: &str) -> Result<Option<AudioTags>, AppError> {
        Ok(self.0.read(|db| db.audio_tags.get(file_id).cloned()))
    }

    async fn insert_item(&self, item: NewMediaItem) -> Result<MediaItem, AppError> {
        self.0.write(|db, now| {
            if db.items.contains_key(&item.id) {
                return Err(conflict("Média", &item.id));
            }
            let row = MediaItem {
                id: item.id,
                kind: item.kind,
                title: item.title,
                sort_title: item.sort_title,
                duration_ms: item.duration_ms,
                match_locked: false,
                match_confidence: None,
                favorite: false,
                watched: false,
                added_at_ms: now,
                updated_at_ms: now,
            };
            db.items.insert(row.id.clone(), row.clone());
            Ok(row)
        })
    }

    async fn get_item(&self, id: &str) -> Result<Option<MediaItem>, AppError> {
        Ok(self.0.read(|db| db.items.get(id).cloned()))
    }

    async fn list_movies(
        &self,
        query: &MovieQuery,
        review_threshold: f64,
    ) -> Result<Page<MovieRow>, AppError> {
        Ok(self
            .0
            .read(|db| movie_page(db, query, review_threshold, &db.progress)))
    }

    async fn set_watched(&self, item_id: &str, watched: bool) -> Result<(), AppError> {
        self.0.write(|db, now| {
            let item = db
                .items
                .get_mut(item_id)
                .ok_or_else(|| not_found("Média", item_id))?;
            item.watched = watched;
            item.updated_at_ms = now;
            Ok(())
        })
    }

    async fn list_series(
        &self,
        query: &SeriesQuery,
        review_threshold: f64,
    ) -> Result<Page<SeriesView>, AppError> {
        Ok(self.0.read(|db| series_page(db, query, review_threshold)))
    }

    async fn series_detail(&self, series_id: &str) -> Result<Option<SeriesDetailView>, AppError> {
        Ok(self.0.read(|db| series_detail(db, series_id, &db.progress)))
    }

    async fn list_episodes(
        &self,
        season_id: &str,
        review_threshold: f64,
    ) -> Result<Vec<EpisodeView>, AppError> {
        self.0
            .read(|db| season_episodes(db, season_id, review_threshold, &db.progress))
    }

    async fn list_artists(&self, query: &ArtistQuery) -> Result<Page<ArtistView>, AppError> {
        Ok(self.0.read(|db| artist_page(db, query)))
    }

    async fn list_albums(&self, query: &AlbumQuery) -> Result<Page<AlbumView>, AppError> {
        Ok(self.0.read(|db| album_page(db, query)))
    }

    async fn album_detail(&self, album_id: &str) -> Result<Option<AlbumDetailView>, AppError> {
        Ok(self.0.read(|db| album_detail(db, album_id)))
    }

    async fn link_file(&self, file_id: &str, item_id: &str) -> Result<(), AppError> {
        self.0.write(|db, _| {
            // File first, as the SQLite UPDATE reports it first.
            if !db.files.contains_key(file_id) {
                return Err(not_found("Fichier", file_id));
            }
            if !db.items.contains_key(item_id) {
                return Err(not_found("Média", item_id));
            }
            if let Some(file) = db.files.get_mut(file_id) {
                file.media_item_id = Some(item_id.to_owned());
            }
            Ok(())
        })
    }
}

#[async_trait]
impl ProgressRepository for Progress {
    async fn get(&self, media_item_id: &str) -> Result<Option<PlaybackProgress>, AppError> {
        Ok(self.0.read(|db| db.progress.get(media_item_id).cloned()))
    }

    async fn save(
        &self,
        media_item_id: &str,
        position_ms: u64,
    ) -> Result<PlaybackProgress, AppError> {
        self.0.write(|db, now| {
            if !db.items.contains_key(media_item_id) {
                return Err(not_found("Média", media_item_id));
            }
            let row = PlaybackProgress {
                media_item_id: media_item_id.to_owned(),
                position_ms,
                updated_at_ms: now,
            };
            db.progress.insert(row.media_item_id.clone(), row.clone());
            Ok(row)
        })
    }

    async fn clear(&self, media_item_id: &str) -> Result<(), AppError> {
        self.0.write(|db, _| {
            db.progress.remove(media_item_id);
            Ok(())
        })
    }
}

#[async_trait]
impl DeviceRepository for Devices {
    async fn list(&self) -> Result<Vec<PairedDevice>, AppError> {
        let mut all: Vec<_> = self.0.read(|db| db.devices.values().cloned().collect());
        all.sort_by(|a: &PairedDevice, b| (a.created_at_ms, &a.id).cmp(&(b.created_at_ms, &b.id)));
        Ok(all)
    }

    async fn insert(&self, device: NewDevice) -> Result<PairedDevice, AppError> {
        self.0.write(|db, now| {
            if db.devices.contains_key(&device.id)
                || db
                    .devices
                    .values()
                    .any(|d| d.token_hash == device.token_hash)
            {
                return Err(conflict("Appareil", &device.id));
            }
            let row = PairedDevice {
                id: device.id,
                name: device.name,
                token_hash: device.token_hash,
                created_at_ms: now,
                last_seen_ms: None,
            };
            db.devices.insert(row.id.clone(), row.clone());
            Ok(row)
        })
    }

    async fn find_by_token_hash(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<PairedDevice>, AppError> {
        Ok(self.0.read(|db| {
            db.devices
                .values()
                .find(|d| d.token_hash == token_hash)
                .cloned()
        }))
    }

    async fn touch(&self, id: &str) -> Result<(), AppError> {
        self.0.write(|db, now| {
            let device = db
                .devices
                .get_mut(id)
                .ok_or_else(|| not_found("Appareil", id))?;
            device.last_seen_ms = Some(now);
            Ok(())
        })
    }

    async fn delete(&self, id: &str) -> Result<(), AppError> {
        self.0.write(|db, _| {
            db.devices
                .remove(id)
                .map(|_| ())
                .ok_or_else(|| not_found("Appareil", id))
        })
    }
}

#[async_trait]
impl ExtensionRepository for Extensions {
    async fn list(&self) -> Result<Vec<ExtensionRecord>, AppError> {
        Ok(self.0.read(|db| db.extensions.values().cloned().collect()))
    }

    async fn get(&self, id: &str) -> Result<Option<ExtensionRecord>, AppError> {
        Ok(self.0.read(|db| db.extensions.get(id).cloned()))
    }

    async fn save(&self, extension: NewExtension) -> Result<ExtensionRecord, AppError> {
        self.0.write(|db, now| {
            let installed_at_ms = db
                .extensions
                .get(&extension.id)
                .map_or(now, |e| e.installed_at_ms);
            let row = ExtensionRecord {
                id: extension.id,
                name: extension.name,
                version: extension.version,
                enabled: extension.enabled,
                granted_permissions: extension.granted_permissions,
                status: extension.status,
                installed_at_ms,
                updated_at_ms: now,
            };
            db.extensions.insert(row.id.clone(), row.clone());
            Ok(row)
        })
    }

    async fn set_status(&self, id: &str, status: ExtensionStatus) -> Result<(), AppError> {
        self.0.write(|db, now| {
            let row = db
                .extensions
                .get_mut(id)
                .ok_or_else(|| not_found("Extension", id))?;
            row.status = status;
            row.updated_at_ms = now;
            Ok(())
        })
    }

    async fn delete(&self, id: &str) -> Result<(), AppError> {
        self.0.write(|db, _| {
            db.extensions
                .remove(id)
                .ok_or_else(|| not_found("Extension", id))?;
            let owned: Vec<String> = db
                .sources
                .values()
                .filter(|s| matches!(&s.kind, SourceKind::Extension { extension_id } if extension_id == id))
                .map(|s| s.id.clone())
                .collect();
            for source_id in owned {
                db.delete_source(&source_id);
            }
            Ok(())
        })
    }
}
