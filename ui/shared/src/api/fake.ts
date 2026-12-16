import type {
  AlbumDetailView,
  AlbumQuery,
  AlbumView,
  AppError,
  ArtistQuery,
  ArtistView,
  ConnectionTest,
  EpisodeView,
  InputAction,
  MovieQuery,
  MovieView,
  Page,
  PlaybackState,
  SeasonView,
  SecretKey,
  SecretStatus,
  SettingEntry,
  SettingValue,
  SettingsSnapshot,
  SeriesDetailView,
  SeriesQuery,
  SeriesView,
  SourceDraft,
  SourceStatus,
  SourceView,
  TrackView,
  UiEvent,
} from "../index";
import type { TvApiClient } from "./client";

/** Mirrors `env_var_name` (crates/core/src/settings/service.rs). */
const envVarName = (key: string) => `OPEN_MOSAIK_${key.toUpperCase().replace(/\./g, "_")}`;
const removeEnv = (name: string) => `Retirez la variable ${name} pour pouvoir le modifier.`;

/** Same shape as Rust's `AppError::validation(...).with_suggestion(...)`. */
function invalid(field: string, message: string, suggestion?: string): AppError {
  return { code: "validation", message, field, suggestion };
}

function validate(entry: SettingEntry, value: SettingValue): AppError | null {
  const { key, kind } = entry.descriptor;
  if (entry.locked_reason !== undefined || entry.source === "env") {
    return invalid(key, "Réglage imposé par l'environnement.", removeEnv(envVarName(key)));
  }
  // Messages and suggestions copied from SettingKind::validate (crates/core/src/settings/model.rs).
  if (kind.type !== value.type) return invalid(key, "Type de valeur incorrect.");
  if (kind.type === "int" && value.type === "int") {
    const step = Math.max(kind.step, 1);
    const v = value.value;
    if (!Number.isInteger(v) || v < kind.min || v > kind.max || (v - kind.min) % step !== 0) {
      const by = step > 1 ? `, par pas de ${step}` : "";
      return invalid(
        key,
        "Valeur hors limites.",
        `Saisissez un entier entre ${kind.min} et ${kind.max}${by}.`,
      );
    }
  }
  if (kind.type === "choice" && value.type === "choice" && !kind.options.includes(value.value)) {
    return invalid(key, "Choix inconnu.", `Valeurs possibles : ${kind.options.join(", ")}.`);
  }
  if (kind.type === "text" && value.type === "text" && value.value.length > kind.max_len) {
    return invalid(key, "Texte trop long.", `${kind.max_len} caractères au maximum.`);
  }
  return null;
}

/**
 * Field checks of `SourceService` (crates/core/src/source_service.rs), only the cases the
 * component tests exercise. Rust stays the source of truth.
 */
function validateSource(draft: SourceDraft): AppError | null {
  if (draft.name.trim() === "") {
    return invalid("name", "Nom manquant.", "Donnez un nom à la source, par exemple « Films ».");
  }
  const s = draft.settings;
  if (s.kind === "local") {
    const path = s.path.trim();
    if (!path.startsWith("/")) {
      const example = "Saisissez le chemin complet du dossier, par exemple /media/films.";
      return invalid("path", path === "" ? "Chemin manquant." : "Chemin relatif.", example);
    }
    return null;
  }
  if (s.host.trim() === "") {
    return invalid(
      "host",
      "Hôte manquant.",
      "Saisissez le nom ou l'adresse IP du serveur, par exemple nas.local ou 192.168.1.10.",
    );
  }
  const port = s.port.trim();
  if (port !== "" && !(/^\d+$/.test(port) && Number(port) >= 1 && Number(port) <= 65535)) {
    return invalid(
      "port",
      "Port invalide.",
      "Un nombre entre 1 et 65535. Laissez vide pour 445, le port SMB standard.",
    );
  }
  if (s.share.trim() === "") {
    return invalid(
      "share",
      "Partage manquant.",
      "Saisissez le nom du partage seul, par exemple Media. Un sous-dossier va dans Dossier.",
    );
  }
  if (s.domain.trim() !== "" && s.user.trim() === "") {
    return invalid(
      "domain",
      "Domaine sans utilisateur.",
      "Videz le domaine, ou saisissez aussi un utilisateur.",
    );
  }
  return null;
}

const PASSWORD_HINT = "Saisissez le mot de passe, ou videz l'utilisateur pour un accès invité.";
const missingPassword = () => invalid("password", "Mot de passe manquant.", PASSWORD_HINT);

const authenticated = (draft: SourceDraft) =>
  draft.settings.kind === "smb" && draft.settings.user.trim() !== "";

function sourceView(id: string, draft: SourceDraft, hasPassword: boolean): SourceView {
  const s = draft.settings;
  const settings = s.kind === "smb" ? { ...s, port: s.port.trim() || "445" } : s;
  const label =
    s.kind === "local"
      ? s.path.trim()
      : [`\\\\${s.host.trim()}`, s.share.trim(), ...s.folder.split("/").filter(Boolean)].join("\\");
  return {
    id,
    name: draft.name.trim(),
    source_type: s.kind,
    settings,
    location_label: label,
    has_password: hasPassword,
    health: null,
    last_scan_at_ms: null,
    editable: true,
  };
}

/** Mirrors `MAX_PAGE_SIZE` (crates/core/src/catalog.rs). */
const MAX_PAGE_SIZE = 200;

/**
 * `count` movies for tests and demos, in the order they entered the library. Every seventh
 * one is « à vérifier », every third one has a poster, a backdrop and an overview, and one in
 * five has no year. None is started.
 */
export function sampleMovies(count: number): MovieView[] {
  return Array.from({ length: count }, (_, i) => ({
    id: `movie-${i + 1}`,
    title: `Film ${String(i + 1).padStart(4, "0")}`,
    year: i % 5 === 4 ? null : 1950 + (i % 70),
    poster: i % 3 === 0 ? String(i % 10).repeat(64) : null,
    backdrop: i % 3 === 0 ? String((i + 1) % 10).repeat(64) : null,
    overview: i % 3 === 0 ? `Résumé du film ${i + 1}.` : null,
    needs_review: i % 7 === 6,
    watched: false,
    favorite: false,
    resume: null,
  }));
}

/** Same order as the SQL of `MediaRepository::list_movies`: ties by title, then id. */
function pageOfMovies(all: readonly MovieView[], query: MovieQuery): Page<MovieView> {
  const dir = query.order === "asc" ? 1 : -1;
  const text = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
  const rows = all
    .map((movie, added) => ({ movie, added }))
    .filter(({ movie }) => {
      if (query.filter === "needs_review") return movie.needs_review;
      if (query.filter === "in_progress") return movie.resume !== null && !movie.watched;
      return true;
    });
  rows.sort((a, b) => {
    let primary = 0;
    if (query.sort === "last_played") {
      // The fake has no progress dates: a started movie later in the list stands for one
      // played more recently. Never played last, whichever the direction.
      const started = (m: MovieView) => m.resume !== null;
      primary =
        Number(started(b.movie)) - Number(started(a.movie)) ||
        (started(a.movie) ? dir * (a.added - b.added) : 0);
    } else if (query.sort === "title") {
      primary = dir * text(a.movie.title.toLowerCase(), b.movie.title.toLowerCase());
    } else if (query.sort === "added") {
      primary = dir * (a.added - b.added);
    } else if (a.movie.year !== null && b.movie.year !== null) {
      primary = dir * (a.movie.year - b.movie.year);
    } else {
      // Unknown years last, whichever the direction.
      primary = Number(a.movie.year === null) - Number(b.movie.year === null);
    }
    return (
      primary ||
      text(a.movie.title.toLowerCase(), b.movie.title.toLowerCase()) ||
      text(a.movie.id, b.movie.id)
    );
  });
  const limit = Math.min(Math.max(query.limit, 1), MAX_PAGE_SIZE);
  return {
    items: rows.slice(query.offset, query.offset + limit).map((r) => structuredClone(r.movie)),
    total: rows.length,
    offset: query.offset,
  };
}

export interface FakeSeason {
  id: string;
  number: number;
  title?: string | null;
  poster?: string | null;
  /** In any order: the fake sorts them by number. */
  episodes: EpisodeView[];
}

export interface FakeSeries {
  id: string;
  title: string;
  year: number | null;
  overview?: string | null;
  poster?: string | null;
  backdrop?: string | null;
  seasons: FakeSeason[];
}

export interface FakeAlbum {
  id: string;
  title: string;
  year: number | null;
  cover?: string | null;
  /** `null` for a compilation. */
  artist: { id: string; name: string } | null;
  /** In any order: the fake sorts them like the SQL (disc, number, untagged last by title). */
  tracks: TrackView[];
}

const notFound = (what: string, id: string): AppError => ({
  code: "not_found",
  message: `${what} introuvable : ${id}`,
});

/** Same as Rust's `PlaybackState::default()`. */
const IDLE_PLAYBACK: PlaybackState = {
  status: "idle",
  media_item_id: null,
  title: null,
  kind: null,
  position_ms: 0,
  duration_ms: null,
  volume: 100,
  video_active: false,
  error: null,
  resume_from_ms: null,
};

const notPlaying = (): AppError => ({ code: "not_playing", message: "Aucune lecture en cours." });

/** Specials (season 0) last, like the SQL of `MediaRepository::series_detail`. */
function orderedSeasons(series: FakeSeries): FakeSeason[] {
  return series.seasons
    .filter((s) => s.episodes.length > 0)
    .sort((a, b) => Number(a.number === 0) - Number(b.number === 0) || a.number - b.number);
}

function seriesCard(series: FakeSeries): SeriesView {
  const episodes = series.seasons.flatMap((s) => s.episodes);
  return {
    id: series.id,
    title: series.title,
    year: series.year,
    poster: series.poster ?? null,
    backdrop: series.backdrop ?? null,
    overview: series.overview ?? null,
    season_count: series.seasons.filter((s) => s.episodes.length > 0).length,
    episode_count: episodes.length,
    unwatched_count: episodes.filter((e) => !e.watched).length,
    needs_review: episodes.some((e) => e.needs_review),
  };
}

function seriesDetail(series: FakeSeries): SeriesDetailView {
  const seasons = orderedSeasons(series);
  // Watching order. An episode left off part way comes first, as in the SQL; the fake has no
  // progress dates, so the first one left off stands for the most recent.
  const unwatched = seasons.flatMap((season) =>
    [...season.episodes]
      .sort((a, b) => a.number - b.number)
      .filter((e) => !e.watched)
      .map((episode) => ({ season, episode })),
  );
  const next =
    unwatched.find(({ episode }) => (episode.resume?.position_ms ?? 0) > 0) ?? unwatched[0];
  const next_episode: SeriesDetailView["next_episode"] = next
    ? { season_id: next.season.id, media_item_id: next.episode.id }
    : null;
  return {
    id: series.id,
    title: series.title,
    year: series.year,
    overview: series.overview ?? null,
    poster: series.poster ?? null,
    backdrop: series.backdrop ?? null,
    seasons: seasons.map((s): SeasonView => ({
      id: s.id,
      number: s.number,
      title: s.title ?? null,
      poster: s.poster ?? null,
      episode_count: s.episodes.length,
      unwatched_count: s.episodes.filter((e) => !e.watched).length,
    })),
    next_episode,
  };
}

/** Same order as `MediaRepository::list_series`: ties by title, then id. */
function pageOfSeries(all: readonly FakeSeries[], query: SeriesQuery): Page<SeriesView> {
  const dir = query.order === "asc" ? 1 : -1;
  const text = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
  // A series with no episode is not listed, as in the SQL.
  const rows = all
    .map((series, added) => ({ card: seriesCard(series), added }))
    .filter((r) => r.card.episode_count > 0);
  rows.sort((a, b) => {
    const primary =
      query.sort === "title"
        ? dir * text(a.card.title.toLowerCase(), b.card.title.toLowerCase())
        : dir * (a.added - b.added);
    return (
      primary ||
      text(a.card.title.toLowerCase(), b.card.title.toLowerCase()) ||
      text(a.card.id, b.card.id)
    );
  });
  const limit = Math.min(Math.max(query.limit, 1), MAX_PAGE_SIZE);
  return {
    items: rows.slice(query.offset, query.offset + limit).map((r) => r.card),
    total: rows.length,
    offset: query.offset,
  };
}

const textOrder = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);

function albumCard(album: FakeAlbum): AlbumView {
  return {
    id: album.id,
    title: album.title,
    year: album.year,
    cover: album.cover ?? null,
    track_count: album.tracks.length,
    artist_id: album.artist?.id ?? null,
    artist_name: album.artist?.name ?? null,
  };
}

/** Same order as `MediaRepository::album_detail`: numbered tracks by disc then number. */
function orderedTracks(album: FakeAlbum): TrackView[] {
  return structuredClone(album.tracks).sort(
    (a, b) =>
      Number(a.number === null) - Number(b.number === null) ||
      (a.disc ?? 1) - (b.disc ?? 1) ||
      (a.number ?? 0) - (b.number ?? 0) ||
      textOrder(a.title.toLowerCase(), b.title.toLowerCase()) ||
      textOrder(a.id, b.id),
  );
}

function pageOf<T>(rows: T[], offset: number, limit: number): Page<T> {
  const size = Math.min(Math.max(limit, 1), MAX_PAGE_SIZE);
  return { items: rows.slice(offset, offset + size), total: rows.length, offset };
}

function pageOfArtists(all: readonly FakeAlbum[], query: ArtistQuery): Page<ArtistView> {
  const dir = query.order === "asc" ? 1 : -1;
  const byArtist = new Map<string, ArtistView>();
  for (const album of [...all].sort((a, b) =>
    textOrder(a.title.toLowerCase(), b.title.toLowerCase()),
  )) {
    if (!album.artist || album.tracks.length === 0) continue;
    const card =
      byArtist.get(album.artist.id) ??
      ({
        id: album.artist.id,
        name: album.artist.name,
        album_count: 0,
        track_count: 0,
        cover: null,
      } satisfies ArtistView);
    card.album_count += 1;
    card.track_count += album.tracks.length;
    // The first album by title that has a cover.
    card.cover ??= album.cover ?? null;
    byArtist.set(album.artist.id, card);
  }
  const rows = [...byArtist.values()].sort(
    (a, b) => dir * textOrder(a.name.toLowerCase(), b.name.toLowerCase()) || textOrder(a.id, b.id),
  );
  return pageOf(rows, query.offset, query.limit);
}

function pageOfAlbums(all: readonly FakeAlbum[], query: AlbumQuery): Page<AlbumView> {
  const dir = query.order === "asc" ? 1 : -1;
  const rows = all
    .filter((a) => a.tracks.length > 0)
    .filter((a) => query.artist_id == null || a.artist?.id === query.artist_id)
    .map(albumCard);
  const title = (a: AlbumView) => a.title.toLowerCase();
  rows.sort((a, b) => {
    let primary = 0;
    if (query.sort === "title") primary = dir * textOrder(title(a), title(b));
    else if (a.year !== null && b.year !== null) primary = dir * (a.year - b.year);
    else primary = Number(a.year === null) - Number(b.year === null);
    return primary || textOrder(title(a), title(b)) || textOrder(a.id, b.id);
  });
  return pageOf(rows, query.offset, query.limit);
}

/**
 * In-memory TvApiClient (hence also an ApiClient) mimicking the Rust semantics (bounds,
 * env locks, write-only secrets) closely enough for component tests. Secret values are kept in a private
 * map for inspection by tests only and are never part of any returned object.
 */
export function createFakeApiClient(
  initial: SettingsSnapshot,
  sources: SourceStatus[] = [],
  views: SourceView[] = [],
  /** In the order they entered the library (what the `added` sort follows). */
  movies: MovieView[] = [],
  /** In the order they entered the library (what the `added` sort follows). */
  shows: FakeSeries[] = [],
  /** Albums with their tracks; the artists are the albums' artists. */
  albums: FakeAlbum[] = [],
) {
  const snapshot: SettingsSnapshot = structuredClone(initial);
  const sourceHealth: SourceStatus[] = structuredClone(sources);
  const sourceViews: SourceView[] = structuredClone(views);
  const movieViews: MovieView[] = structuredClone(movies);
  const movieRequests: MovieQuery[] = [];
  let moviesError: AppError | null = null;
  const seriesList: FakeSeries[] = structuredClone(shows);
  const seriesRequests: SeriesQuery[] = [];
  const episodeRequests: string[] = [];
  let seriesError: AppError | null = null;
  let episodesError: AppError | null = null;
  const albumList: FakeAlbum[] = structuredClone(albums);
  const albumRequests: AlbumQuery[] = [];
  const albumDetailRequests: string[] = [];
  let musicError: AppError | null = null;
  const sourcePasswords = new Map<string, string>();
  let connectionTest: ConnectionTest = { status: "online", message: "Connexion réussie." };
  let nextSourceId = 1;
  const secretValues = new Map<SecretKey, string>();
  const uiListeners = new Set<(event: UiEvent) => void>();
  const inputs: InputAction[] = [];
  let playback: PlaybackState = structuredClone(IDLE_PLAYBACK);
  const playRequests: string[] = [];
  let clipboard = "";

  const snap = () => structuredClone(snapshot);
  const setStatus = (key: SecretKey, patch: Partial<SecretStatus>): SecretStatus => {
    const current = snapshot.secrets.find((s) => s.key === key);
    if (!current) throw { code: "not_found", message: "Secret inconnu", field: key } as AppError;
    Object.assign(current, patch);
    return structuredClone(current);
  };
  const lockError = (key: SecretKey): AppError | null => {
    const s = snapshot.secrets.find((x) => x.key === key);
    if (s?.state === "env_locked") {
      return invalid(key, "Secret imposé par l'environnement.", removeEnv(envVarName(key)));
    }
    return null;
  };

  const withHealth = (view: SourceView): SourceView => ({
    ...structuredClone(view),
    health: sourceHealth.find((h) => h.source_id === view.id)?.health ?? null,
  });
  // A seeded view with `has_password` stands for a password stored before the test.
  const hasStoredPassword = (id: string) =>
    sourcePasswords.has(id) || sourceViews.some((v) => v.id === id && v.has_password);
  const findSource = (id: string) => {
    const view = sourceViews.find((v) => v.id === id);
    if (!view) throw { code: "not_found", message: `Source introuvable : ${id}` } as AppError;
    return view;
  };
  const checkPassword = (draft: SourceDraft, password: string | undefined, stored: boolean) => {
    if (!authenticated(draft)) return;
    if (password !== undefined && password.trim() === "") {
      throw invalid("password", "Mot de passe vide.", PASSWORD_HINT);
    }
    if (password === undefined && !stored) throw missingPassword();
  };

  // Plays the backend's part: the state changes and a `playback` event goes out.
  const setPlayback = (next: PlaybackState) => {
    playback = structuredClone(next);
    const event: UiEvent = { type: "playback", state: structuredClone(next) };
    uiListeners.forEach((l) => l(event));
  };
  const isOpen = () => playback.status === "playing" || playback.status === "paused";
  // The fake has no engine: a work starts playing at once, its video drawn.
  const findWork = (id: string): Pick<PlaybackState, "title" | "kind" | "duration_ms"> | null => {
    const movie = movieViews.find((m) => m.id === id);
    if (movie) return { title: movie.title, kind: "movie", duration_ms: null };
    const episode = seriesList
      .flatMap((s) => s.seasons)
      .flatMap((s) => s.episodes)
      .find((e) => e.id === id);
    if (episode) return { title: episode.title, kind: "episode", duration_ms: episode.duration_ms };
    const track = albumList.flatMap((a) => a.tracks).find((t) => t.id === id);
    if (track) return { title: track.title, kind: "track", duration_ms: track.duration_ms };
    return null;
  };
  const setPaused = (paused: boolean) => {
    if (!isOpen()) throw notPlaying();
    setPlayback({ ...playback, status: paused ? "paused" : "playing" });
  };

  const client: TvApiClient & {
    _secretValue(key: SecretKey): string | undefined;
    /** Password stored for a source, for tests only: never returned by the client. */
    _sourcePassword(sourceId: string): string | undefined;
    /** What the next `testSource` calls resolve with, once the draft is valid. */
    _setConnectionTest(result: ConnectionTest): void;
    /** Queries received by `listMovies`, oldest first. */
    _movieRequests(): MovieQuery[];
    /** Makes `listMovies` reject with this error until called with `null`. */
    _failMovies(error: AppError | null): void;
    /** Queries received by `listSeries`, oldest first. */
    _seriesRequests(): SeriesQuery[];
    /** Season ids received by `listEpisodes`, oldest first. */
    _episodeRequests(): string[];
    /** Makes `listSeries` and `seriesDetail` reject with this error until called with `null`. */
    _failSeries(error: AppError | null): void;
    /** Makes `listEpisodes` reject with this error until called with `null`. */
    _failEpisodes(error: AppError | null): void;
    /** Replaces what an episode's resume point and watched flag are, as playback would. */
    _setEpisodeState(episodeId: string, state: Pick<EpisodeView, "watched" | "resume">): void;
    /** Queries received by `listAlbums`, oldest first. */
    _albumRequests(): AlbumQuery[];
    /** Album ids received by `albumDetail`, oldest first. */
    _albumDetailRequests(): string[];
    /** Makes the music queries reject with this error until called with `null`. */
    _failMusic(error: AppError | null): void;
    /** Actions received by `sendInput`, oldest first. */
    _inputs(): InputAction[];
    /** Media ids received by `play`, oldest first. */
    _playRequests(): string[];
    /** Plays the backend's part: sends an event as `UiBridge` would (a `source_health`
     * event also updates what `getSourceHealth` returns, like the registry, and a `playback`
     * event what `getPlaybackState` returns). */
    _emitUiEvent(event: UiEvent): void;
    /** What `readClipboardText` resolves with, as if copied in another application. */
    _setClipboard(text: string): void;
  } = {
    sendInput: async (action) => {
      inputs.push(action);
    },
    getSettings: async () => snap(),
    updateSettings: async (patch) => {
      for (const change of patch.changes) {
        const entry = snapshot.entries.find((e) => e.descriptor.key === change.key);
        if (!entry) throw invalid(change.key, "Réglage inconnu.");
        const err = validate(entry, change.value);
        if (err) throw err;
      }
      // Validated as a whole first: a patch is applied atomically.
      for (const change of patch.changes) {
        const entry = snapshot.entries.find((e) => e.descriptor.key === change.key)!;
        entry.value = structuredClone(change.value);
        entry.source = "stored";
      }
      return snap();
    },
    setSecret: async (key, value) => {
      const err = lockError(key);
      if (err) throw err;
      if (value.length === 0) {
        throw invalid(
          key,
          "La valeur ne peut pas être vide.",
          "Saisissez la valeur, ou utilisez « Effacer » pour la retirer.",
        );
      }
      secretValues.set(key, value);
      return setStatus(key, {
        configured: true,
        source: "keyring",
        state: "ok",
        message: undefined,
      });
    },
    clearSecret: async (key) => {
      const err = lockError(key);
      if (err) throw err;
      secretValues.delete(key);
      return setStatus(key, { configured: false, source: "none", state: "ok", message: undefined });
    },
    getSourceHealth: async () => structuredClone(sourceHealth),
    // No files behind the fake: a known source scans to an empty report.
    rescanSource: async (sourceId) => {
      if (!sourceHealth.some((s) => s.source_id === sourceId)) {
        throw { code: "not_found", message: `source inconnue : ${sourceId}` } as AppError;
      }
      return {
        generation: 1,
        added: 0,
        modified: 0,
        unchanged: 0,
        restored: 0,
        marked_missing: 0,
        purged: 0,
        recognized: 0,
      };
    },
    listSources: async () =>
      sourceViews
        .map(withHealth)
        .sort((a, b) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id)),
    testSource: async (draft, password, sourceId) => {
      const err = validateSource(draft);
      if (err) throw err;
      const stored = sourceId !== undefined && hasStoredPassword(sourceId);
      checkPassword(draft, password, stored);
      return structuredClone(connectionTest);
    },
    createSource: async (draft, password) => {
      const err = validateSource(draft);
      if (err) throw err;
      checkPassword(draft, password, false);
      const id = `source-${nextSourceId++}`;
      if (authenticated(draft) && password !== undefined) sourcePasswords.set(id, password);
      const view = sourceView(id, draft, sourcePasswords.has(id));
      sourceViews.push(view);
      sourceHealth.push({ source_id: id, health: "online" });
      return withHealth(view);
    },
    updateSource: async (sourceId, draft, password) => {
      const current = findSource(sourceId);
      if (current.source_type !== draft.settings.kind) {
        throw invalid(
          "kind",
          "Le type d'une source ne change pas.",
          "Supprimez la source, puis ajoutez-en une nouvelle.",
        );
      }
      const err = validateSource(draft);
      if (err) throw err;
      const stored = hasStoredPassword(sourceId);
      checkPassword(draft, password, stored);
      if (!authenticated(draft)) sourcePasswords.delete(sourceId);
      else if (password !== undefined) sourcePasswords.set(sourceId, password);
      const view = sourceView(sourceId, draft, authenticated(draft) && (stored || !!password));
      sourceViews[sourceViews.indexOf(current)] = view;
      return withHealth(view);
    },
    deleteSource: async (sourceId) => {
      const current = findSource(sourceId);
      sourceViews.splice(sourceViews.indexOf(current), 1);
      sourcePasswords.delete(sourceId);
      const i = sourceHealth.findIndex((h) => h.source_id === sourceId);
      if (i >= 0) sourceHealth.splice(i, 1);
    },
    listMovies: async (query) => {
      movieRequests.push({ ...query });
      if (moviesError) throw structuredClone(moviesError);
      return pageOfMovies(movieViews, query);
    },
    listSeries: async (query) => {
      seriesRequests.push({ ...query });
      if (seriesError) throw structuredClone(seriesError);
      return pageOfSeries(seriesList, query);
    },
    seriesDetail: async (seriesId) => {
      if (seriesError) throw structuredClone(seriesError);
      const series = seriesList.find((s) => s.id === seriesId);
      if (!series) throw notFound("Série", seriesId);
      return seriesDetail(series);
    },
    listEpisodes: async (seasonId) => {
      episodeRequests.push(seasonId);
      if (episodesError) throw structuredClone(episodesError);
      const season = seriesList.flatMap((s) => s.seasons).find((s) => s.id === seasonId);
      if (!season) throw notFound("Saison", seasonId);
      return structuredClone([...season.episodes].sort((a, b) => a.number - b.number));
    },
    listArtists: async (query) => {
      if (musicError) throw structuredClone(musicError);
      return structuredClone(pageOfArtists(albumList, query));
    },
    listAlbums: async (query) => {
      albumRequests.push({ ...query });
      if (musicError) throw structuredClone(musicError);
      return structuredClone(pageOfAlbums(albumList, query));
    },
    albumDetail: async (albumId) => {
      albumDetailRequests.push(albumId);
      if (musicError) throw structuredClone(musicError);
      const album = albumList.find((a) => a.id === albumId);
      if (!album) throw notFound("Album", albumId);
      return { album: albumCard(album), tracks: orderedTracks(album) } satisfies AlbumDetailView;
    },
    getPlaybackState: async () => structuredClone(playback),
    play: async (mediaItemId) => {
      playRequests.push(mediaItemId);
      const work = findWork(mediaItemId);
      if (!work) throw notFound("Média", mediaItemId);
      setPlayback({
        ...IDLE_PLAYBACK,
        ...work,
        status: "playing",
        media_item_id: mediaItemId,
        volume: playback.volume,
        // Like the backend: a track has no video to draw.
        video_active: work.kind !== "track",
      });
    },
    pause: async () => setPaused(true),
    resume: async () => setPaused(false),
    togglePause: async () => setPaused(playback.status !== "paused"),
    stop: async () => setPlayback({ ...IDLE_PLAYBACK, volume: playback.volume }),
    seek: async (to) => {
      if (!isOpen()) throw notPlaying();
      const seconds =
        to.mode === "absolute" ? to.seconds : playback.position_ms / 1000 + to.seconds;
      if (!Number.isFinite(seconds)) throw invalid("seconds", "Position invalide.");
      let ms = Math.max(0, Math.round(seconds * 1000));
      if (playback.duration_ms !== null) ms = Math.min(ms, playback.duration_ms);
      setPlayback({ ...playback, position_ms: ms });
    },
    setVolume: async (volume) => {
      setPlayback({ ...playback, volume: Math.min(Math.max(Math.round(volume), 0), 100) });
    },
    onUiEvent: (listener) => {
      uiListeners.add(listener);
      return Object.assign(
        () => {
          uiListeners.delete(listener);
        },
        { ready: Promise.resolve() },
      );
    },
    readClipboardText: async () => clipboard,
    _setClipboard: (text) => {
      clipboard = text;
    },
    _secretValue: (key) => secretValues.get(key),
    _sourcePassword: (sourceId) => sourcePasswords.get(sourceId),
    _setConnectionTest: (result) => {
      connectionTest = structuredClone(result);
    },
    _movieRequests: () => movieRequests.map((q) => ({ ...q })),
    _failMovies: (error) => {
      moviesError = error && structuredClone(error);
    },
    _seriesRequests: () => seriesRequests.map((q) => ({ ...q })),
    _episodeRequests: () => [...episodeRequests],
    _failSeries: (error) => {
      seriesError = error && structuredClone(error);
    },
    _failEpisodes: (error) => {
      episodesError = error && structuredClone(error);
    },
    _setEpisodeState: (episodeId, state) => {
      const episode = seriesList
        .flatMap((s) => s.seasons)
        .flatMap((s) => s.episodes)
        .find((e) => e.id === episodeId);
      if (episode) Object.assign(episode, structuredClone(state));
    },
    _albumRequests: () => albumRequests.map((q) => ({ ...q })),
    _albumDetailRequests: () => [...albumDetailRequests],
    _failMusic: (error) => {
      musicError = error && structuredClone(error);
    },
    _inputs: () => [...inputs],
    _playRequests: () => [...playRequests],
    _emitUiEvent: (event) => {
      if (event.type === "source_health") {
        const status = { source_id: event.source_id, health: event.health };
        const i = sourceHealth.findIndex((s) => s.source_id === event.source_id);
        if (i >= 0) sourceHealth[i] = status;
        else sourceHealth.push(status);
      }
      if (event.type === "playback") playback = structuredClone(event.state);
      uiListeners.forEach((l) => l(event));
    },
  };
  return client;
}
