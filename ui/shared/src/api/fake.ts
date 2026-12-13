import type {
  AppError,
  ConnectionTest,
  InputAction,
  MovieQuery,
  MovieView,
  Page,
  SecretKey,
  SecretStatus,
  SettingEntry,
  SettingValue,
  SettingsSnapshot,
  SourceDraft,
  SourceStatus,
  SourceView,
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
 * one is « à vérifier », every third one has a poster, and one in five has no year.
 */
export function sampleMovies(count: number): MovieView[] {
  return Array.from({ length: count }, (_, i) => ({
    id: `movie-${i + 1}`,
    title: `Film ${String(i + 1).padStart(4, "0")}`,
    year: i % 5 === 4 ? null : 1950 + (i % 70),
    poster: i % 3 === 0 ? String(i % 10).repeat(64) : null,
    needs_review: i % 7 === 6,
    watched: false,
    favorite: false,
  }));
}

/** Same order as the SQL of `MediaRepository::list_movies`: ties by title, then id. */
function pageOfMovies(all: readonly MovieView[], query: MovieQuery): Page<MovieView> {
  const dir = query.order === "asc" ? 1 : -1;
  const text = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
  const rows = all
    .map((movie, added) => ({ movie, added }))
    .filter(({ movie }) => query.filter === "all" || movie.needs_review);
  rows.sort((a, b) => {
    let primary = 0;
    if (query.sort === "title") {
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
) {
  const snapshot: SettingsSnapshot = structuredClone(initial);
  const sourceHealth: SourceStatus[] = structuredClone(sources);
  const sourceViews: SourceView[] = structuredClone(views);
  const movieViews: MovieView[] = structuredClone(movies);
  const movieRequests: MovieQuery[] = [];
  let moviesError: AppError | null = null;
  const sourcePasswords = new Map<string, string>();
  let connectionTest: ConnectionTest = { status: "online", message: "Connexion réussie." };
  let nextSourceId = 1;
  const secretValues = new Map<SecretKey, string>();
  const uiListeners = new Set<(event: UiEvent) => void>();
  const inputs: InputAction[] = [];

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
    /** Actions received by `sendInput`, oldest first. */
    _inputs(): InputAction[];
    /** Plays the backend's part: sends an event as `UiBridge` would (a `source_health`
     * event also updates what `getSourceHealth` returns, like the registry). */
    _emitUiEvent(event: UiEvent): void;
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
    onUiEvent: (listener) => {
      uiListeners.add(listener);
      return () => uiListeners.delete(listener);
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
    _inputs: () => [...inputs],
    _emitUiEvent: (event) => {
      if (event.type === "source_health") {
        const status = { source_id: event.source_id, health: event.health };
        const i = sourceHealth.findIndex((s) => s.source_id === event.source_id);
        if (i >= 0) sourceHealth[i] = status;
        else sourceHealth.push(status);
      }
      uiListeners.forEach((l) => l(event));
    },
  };
  return client;
}
