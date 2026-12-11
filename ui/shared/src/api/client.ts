import type {
  InputAction,
  ScanReport,
  SecretKey,
  SecretStatus,
  SettingsPatch,
  SettingsSnapshot,
  SourceStatus,
  UiEvent,
} from "../index";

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
  /** Events pushed by the backend (`UiBridge`). Returns the unsubscribe function. */
  onUiEvent(listener: (event: UiEvent) => void): () => void;
}
