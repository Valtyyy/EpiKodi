import type {
  AlbumDetailView,
  AlbumQuery,
  AlbumView,
  ArtistQuery,
  ArtistView,
  ConnectionTest,
  EpisodeView,
  InputAction,
  MovieQuery,
  MovieView,
  Page,
  PlaybackState,
  ScanReport,
  SeriesDetailView,
  SeriesQuery,
  SeriesView,
  SecretKey,
  SecretStatus,
  SeekTo,
  SettingsPatch,
  SettingsSnapshot,
  SourceDraft,
  SourceStatus,
  SourceView,
  UiEvent,
} from "../index";

/**
 * What `onUiEvent` returns: call it to unsubscribe. `ready` resolves once the listener is
 * registered (asynchronous over Tauri IPC): only an event emitted after that reaches it, so a
 * snapshot meant to be followed by the events must be fetched after `ready`.
 */
export type UiEventSubscription = (() => void) & { readonly ready: Promise<void> };

/**
 * What both the TV and the phone may ask of the backend, so a component written against
 * it runs on either device. Rejections are `AppError` objects.
 */
export interface ApiClient {
  /** Same effect as the matching living-room key on the TV (ARCHITECTURE.md section 6). */
  sendInput(action: InputAction): Promise<void>;
}

/**
 * TV-only operations, reachable through Tauri IPC only: the control API exposes no
 * settings route (ARCHITECTURE.md section 9), so the phone client cannot implement them.
 */
export interface TvApiClient extends ApiClient {
  getSettings(): Promise<SettingsSnapshot>;
  updateSettings(patch: SettingsPatch): Promise<SettingsSnapshot>;
  /** Write-only: the value goes in, only a status comes out (C7). */
  setSecret(key: SecretKey, value: string): Promise<SecretStatus>;
  clearSecret(key: SecretKey): Promise<SecretStatus>;
  /** Last known state of every source; changes then arrive as `source_health` UI events. */
  getSourceHealth(): Promise<SourceStatus[]>;
  /** Scans the source and writes the result. A failed listing writes nothing (C6). */
  rescanSource(sourceId: string): Promise<ScanReport>;
  /** Every source with its last known health. Never contacts a source. */
  listSources(): Promise<SourceView[]>;
  /**
   * Tests the form as typed, before saving. Only an invalid field rejects: a source that
   * does not answer resolves as `unverified`, which never prevents saving.
   * `password` is write-only (C7); without it, an edited source uses its stored one.
   */
  testSource(draft: SourceDraft, password?: string, sourceId?: string): Promise<ConnectionTest>;
  createSource(draft: SourceDraft, password?: string): Promise<SourceView>;
  /** Without `password`, the stored one is kept; a guest share clears it. */
  updateSource(sourceId: string, draft: SourceDraft, password?: string): Promise<SourceView>;
  /** Removes the source, its files and its stored password. */
  deleteSource(sourceId: string): Promise<void>;
  /**
   * One page of the movie grid, read from the database only: no provider and no source is
   * contacted, so it answers offline (C6). Moves to `ApiClient` once the control API
   * serves `GET /api/v1/movies` to the phone.
   */
  listMovies(query: MovieQuery): Promise<Page<MovieView>>;
  /** One page of the series grid, database only (C6). */
  listSeries(query: SeriesQuery): Promise<Page<SeriesView>>;
  /** A series and its seasons. Rejects with `not_found` for an unknown id. */
  seriesDetail(seriesId: string): Promise<SeriesDetailView>;
  /** The episodes of a season, with their resume point. Rejects with `not_found`. */
  listEpisodes(seasonId: string): Promise<EpisodeView[]>;
  /** One page of the artist grid (album artists), database only (C6). */
  listArtists(query: ArtistQuery): Promise<Page<ArtistView>>;
  /** One page of albums, those of `query.artist_id` if set, database only (C6). */
  listAlbums(query: AlbumQuery): Promise<Page<AlbumView>>;
  /** An album and its ordered tracks. Rejects with `not_found` for an unknown id. */
  albumDetail(albumId: string): Promise<AlbumDetailView>;
  /**
   * The shared playback state now, for a page that (re)subscribes late; changes then arrive
   * as `playback` UI events.
   */
  getPlaybackState(): Promise<PlaybackState>;
  /**
   * Plays a work from the start. Rejects with `not_found`, `file_missing`, at once with
   * `source_unreachable` when its source is known to be down (C6), and with
   * `smb_playback_unavailable` for a share when the loopback stream gateway cannot listen.
   */
  play(mediaItemId: string): Promise<void>;
  /** Rejects with `not_playing` when no file is open, like `resume`, `togglePause`, `seek`. */
  pause(): Promise<void>;
  resume(): Promise<void>;
  togglePause(): Promise<void>;
  stop(): Promise<void>;
  /** Clamped to the file by the backend. */
  seek(to: SeekTo): Promise<void>;
  /** 0 to 100, clamped. */
  setVolume(volume: number): Promise<void>;
  /**
   * Text of the system clipboard, empty when it holds none. Read natively: the virtual
   * keyboard is no editable element, so the webview never fires its own paste there.
   */
  readClipboardText(): Promise<string>;
  /** Events pushed by the backend (`UiBridge`). Returns the unsubscribe function. */
  onUiEvent(listener: (event: UiEvent) => void): UiEventSubscription;
}
