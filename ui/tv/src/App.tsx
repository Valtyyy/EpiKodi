import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import {
  TvApiProvider,
  formatError,
  useRovingGrid,
  type SettingsSnapshot,
  type TvApiClient,
} from "@om/shared";
import { usePlaybackState, useTransparentPage } from "./api/playback";
import { useSettings } from "./api/settings";
import { createTauriApiClient } from "./api/tauri";
import { AnnouncerProvider, controlClass } from "./components";
import { TvInput } from "./input/TvInput";
import { MusicScreen } from "./music/MusicScreen";
import { MoviesScreen } from "./movies/MoviesScreen";
import { SeriesScreen } from "./series/SeriesScreen";
import { SettingsScreen } from "./settings/SettingsScreen";
import { SourcesScreen } from "./sources/SourcesScreen";
import { FIRST_RUN_KEY } from "./wizard/constants";
import { PlaybackScreen } from "./playback/PlaybackScreen";
import { usePlayMedia, type PlayMedia } from "./playback/usePlayMedia";
import { FirstRunWizard } from "./wizard/FirstRunWizard";

const tauriClient = createTauriApiClient();

function needsWizard(snapshot: SettingsSnapshot): boolean {
  const entry = snapshot.entries.find((e) => e.descriptor.key === FIRST_RUN_KEY);
  return entry?.value.type === "bool" && !entry.value.value;
}

const TABS = [
  { id: "movies", label: "Films" },
  { id: "series", label: "Séries" },
  { id: "music", label: "Musique" },
  { id: "sources", label: "Sources" },
  { id: "settings", label: "Réglages" },
] as const;

type TabId = (typeof TABS)[number]["id"];

function renderScreen(tab: TabId, play: PlayMedia) {
  switch (tab) {
    case "movies":
      return <MoviesScreen onSelect={(movie) => void play.playMedia(movie.id)} />;
    case "series":
      return <SeriesScreen onPlay={(id) => void play.playMedia(id)} />;
    case "music":
      return (
        <MusicScreen
          onPlayTrack={(id) => void play.playMedia(id)}
          onPlayAlbum={(id) => void play.playAlbum(id)}
        />
      );
    case "sources":
      return <SourcesScreen />;
    case "settings":
      return <SettingsScreen />;
  }
}

/**
 * The screens behind a tab bar; a tab is selected when it takes focus. Down enters
 * the screen, Up from the screen's first row comes back: each screen's roving grid keeps
 * the arrows at its edges, so the hand-over happens here.
 */
function Home() {
  const id = useId();
  const [tab, setTab] = useState<TabId>("movies");
  const grid = useRovingGrid({ rowLengths: [TABS.length] });
  const panel = useRef<HTMLDivElement>(null);
  const play = usePlayMedia();

  function selectTab(next: TabId) {
    // A refused start belongs to the screen it came from.
    if (next !== tab) play.clearError();
    setTab(next);
  }

  function onPanelKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    const target = e.target;
    // Inside a dialog the arrows belong to it, even at its top edge.
    if (e.key !== "ArrowUp" || !(target instanceof Element) || target.closest("[aria-modal]")) {
      return;
    }
    // The grid already ran: focus that did not move means the top edge was reached.
    if (document.activeElement === target) grid.focusActive();
  }

  return (
    <>
      <div role="tablist" aria-label="Écrans" className="mx-auto flex max-w-5xl gap-3 px-8 pt-8">
        {TABS.map((t, i) => {
          const item = grid.getItemProps(0, i);
          return (
            <button
              key={t.id}
              {...item}
              type="button"
              role="tab"
              id={`${id}-${t.id}`}
              aria-selected={t.id === tab}
              aria-controls={`${id}-panel`}
              className={`${controlClass} aria-selected:underline`}
              onClick={() => selectTab(t.id)}
              onFocus={() => {
                item.onFocus();
                selectTab(t.id);
              }}
              onKeyDown={(e) => {
                if (e.key === "ArrowDown") {
                  e.preventDefault();
                  panel.current?.querySelector<HTMLElement>('[tabindex="0"]')?.focus();
                }
                item.onKeyDown(e);
              }}
            >
              {t.label}
            </button>
          );
        })}
      </div>
      {/* Announced once by `usePlayMedia`: no live region of its own. */}
      {play.error !== null && (
        <p className="mx-auto max-w-5xl px-8 pt-6 text-tv-md text-danger">{play.error}</p>
      )}
      <div
        ref={panel}
        role="tabpanel"
        id={`${id}-panel`}
        aria-labelledby={`${id}-${tab}`}
        onKeyDown={onPanelKeyDown}
      >
        {renderScreen(tab, play)}
      </div>
    </>
  );
}

function Root() {
  const { data: snapshot, error } = useSettings();
  const [wizardDone, setWizardDone] = useState(false);

  // A failed refetch keeps the last snapshot: only a first load that failed is fatal.
  if (error && !snapshot) {
    return (
      <main className="p-8">
        <p role="alert" className="text-tv-md text-danger">
          {formatError(error)}
        </p>
      </main>
    );
  }
  if (!snapshot) {
    return (
      <main className="p-8">
        <p role="status" className="text-tv-md text-content-muted">
          Chargement…
        </p>
      </main>
    );
  }
  if (needsWizard(snapshot) && !wizardDone) {
    return <FirstRunWizard secrets={snapshot.secrets} onDone={() => setWizardDone(true)} />;
  }
  return <Home />;
}

/**
 * While a work is open the screens stay mounted but hidden, so that they come back as they
 * were, and the playback screen takes over: transparent over the video (plan A), a plain
 * panel without one. A track opens it too, with no video behind.
 *
 * Hiding does not move focus: OK on the remote would click the invisible control that
 * kept it (`inputHandler` acts on `activeElement`). So the screens are also `inert`, the
 * playback screen takes focus, and the control that launched the work gets it back when
 * playback ends, wherever the user came from (`back`, end of file, error).
 */
function Screens() {
  const state = usePlaybackState();
  const open = state.status !== "idle";
  useTransparentPage(state.video_active);
  const screens = useRef<HTMLDivElement>(null);
  const lastFocused = useRef<HTMLElement | null>(null);
  const cache = useQueryClient();

  useEffect(() => {
    if (!open) return;
    const container = screens.current;
    return () => {
      // That control may be gone (list refreshed meanwhile), or never known (page loaded
      // during playback): the current tab then, rather than <body> where OK does nothing.
      const back = lastFocused.current?.isConnected
        ? lastFocused.current
        : container?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');
      back?.focus();
      // The screens stayed mounted, so nothing refetched them: the work just played has a
      // new resume point or « Vu » mark that the cached lists do not show.
      void cache.invalidateQueries({ queryKey: ["movies"] });
      void cache.invalidateQueries({ queryKey: ["series"] });
    };
  }, [open, cache]);

  return (
    <>
      <div
        ref={screens}
        hidden={open}
        inert={open}
        // Followed rather than read on opening: the playback screen focuses itself in an
        // effect that runs before this one's.
        onFocus={(e) => {
          if (e.target instanceof HTMLElement) lastFocused.current = e.target;
        }}
      >
        <Root />
      </div>
      {open && <PlaybackScreen state={state} />}
    </>
  );
}

function App({ client = tauriClient }: { client?: TvApiClient }) {
  return (
    <TvApiProvider client={client}>
      <TvInput>
        <AnnouncerProvider>
          <Screens />
        </AnnouncerProvider>
      </TvInput>
    </TvApiProvider>
  );
}

export default App;
