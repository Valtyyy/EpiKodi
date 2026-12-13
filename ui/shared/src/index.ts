// Types generated from Rust by ts-rs (`pnpm gen:types`). Never hand-write them.
export type { AppError } from "./generated/AppError";
export type { PingReply } from "./generated/PingReply";
export type { ApplyMoment } from "./generated/ApplyMoment";
export type { SecretKey } from "./generated/SecretKey";
export type { SecretSource } from "./generated/SecretSource";
export type { SecretState } from "./generated/SecretState";
export type { SecretStatus } from "./generated/SecretStatus";
export type { SettingChange } from "./generated/SettingChange";
export type { SettingDescriptor } from "./generated/SettingDescriptor";
export type { SettingEntry } from "./generated/SettingEntry";
export type { SettingKind } from "./generated/SettingKind";
export type { SettingSource } from "./generated/SettingSource";
export type { SettingValue } from "./generated/SettingValue";
export type { SettingWarning } from "./generated/SettingWarning";
export type { SettingsPatch } from "./generated/SettingsPatch";
export type { SettingsSnapshot } from "./generated/SettingsSnapshot";
export type { InputAction } from "./generated/InputAction";
export type { UiEvent } from "./generated/UiEvent";
export type { SourceHealth } from "./generated/SourceHealth";
export type { SourceStatus } from "./generated/SourceStatus";
export type { ScanReport } from "./generated/ScanReport";
export type { ConnectionStatus } from "./generated/ConnectionStatus";
export type { ConnectionTest } from "./generated/ConnectionTest";
export type { SourceDraft } from "./generated/SourceDraft";
export type { SourceSettings } from "./generated/SourceSettings";
export type { SourceType } from "./generated/SourceType";
export type { SourceView } from "./generated/SourceView";
export type { MovieFilter } from "./generated/MovieFilter";
export type { MovieQuery } from "./generated/MovieQuery";
export type { MovieSort } from "./generated/MovieSort";
export type { MovieView } from "./generated/MovieView";
export type { Page } from "./generated/Page";
export type { SortOrder } from "./generated/SortOrder";
export type { AlbumDetailView } from "./generated/AlbumDetailView";
export type { AlbumQuery } from "./generated/AlbumQuery";
export type { AlbumSort } from "./generated/AlbumSort";
export type { AlbumView } from "./generated/AlbumView";
export type { ArtistQuery } from "./generated/ArtistQuery";
export type { ArtistView } from "./generated/ArtistView";
export type { TrackView } from "./generated/TrackView";
export type { EpisodeResume } from "./generated/EpisodeResume";
export type { EpisodeView } from "./generated/EpisodeView";
export type { NextEpisode } from "./generated/NextEpisode";
export type { SeasonView } from "./generated/SeasonView";
export type { SeriesDetailView } from "./generated/SeriesDetailView";
export type { SeriesQuery } from "./generated/SeriesQuery";
export type { SeriesSort } from "./generated/SeriesSort";
export type { SeriesView } from "./generated/SeriesView";
export type { MediaKind } from "./generated/MediaKind";
export type { PlaybackState } from "./generated/PlaybackState";
export type { PlaybackStatus } from "./generated/PlaybackStatus";
export type { SeekTo } from "./generated/SeekTo";

export {
  useRovingGrid,
  findNext,
  createSpatialNavigation,
  focusRing,
  NAV_ITEM_ATTR,
  NAV_ZONE_ATTR,
} from "./focus";
export type {
  GridItemProps,
  GridPosition,
  RovingGrid,
  UseRovingGridOptions,
  Direction,
  Rect,
  SpatialNavigation,
} from "./focus";

export { ACTION_KEY, createInputHandler } from "./input";
export type { FocusMover, InputHandler } from "./input";

export { artworkUrl } from "./artwork";

export { errorField, formatError, isAppError, toAppError } from "./errors";

export {
  ApiProvider,
  TvApiProvider,
  createQueryClient,
  useApi,
  useTvApi,
  createFakeApiClient,
  sampleMovies,
} from "./api";
export type {
  ApiClient,
  ApiProviderProps,
  FakeAlbum,
  FakeSeason,
  FakeSeries,
  TvApiClient,
  TvApiProviderProps,
} from "./api";

export {
  applyTheme,
  parseTheme,
  contrastRatio,
  CONTRAST_PAIRS,
  MIN_CONTRAST,
  THEME_COLORS,
} from "./theme";
export type { Theme, ThemeColor, ThemeResult } from "./theme";
