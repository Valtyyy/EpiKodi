import type {
  AppError,
  InputAction,
  SecretKey,
  SecretStatus,
  SettingEntry,
  SettingValue,
  SettingsSnapshot,
  SourceStatus,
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
 * In-memory TvApiClient (hence also an ApiClient) mimicking the Rust semantics (bounds,
 * env locks, write-only secrets) closely enough for component tests. Secret values are kept in a private
 * map for inspection by tests only and are never part of any returned object.
 */
export function createFakeApiClient(initial: SettingsSnapshot, sources: SourceStatus[] = []) {
  const snapshot: SettingsSnapshot = structuredClone(initial);
  const sourceHealth: SourceStatus[] = structuredClone(sources);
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

  const client: TvApiClient & {
    _secretValue(key: SecretKey): string | undefined;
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
      };
    },
    onUiEvent: (listener) => {
      uiListeners.add(listener);
      return () => uiListeners.delete(listener);
    },
    _secretValue: (key) => secretValues.get(key),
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
