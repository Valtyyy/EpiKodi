import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import {
  TvApiProvider,
  focusRing,
  formatError,
  useRovingGrid,
  type SettingsSnapshot,
  type TvApiClient,
} from "@om/shared";
import { usePlaybackState, useTransparentPage } from "./api/playback";
import { useSettings } from "./api/settings";
import { createTauriApiClient } from "./api/tauri";
import { AnnouncerProvider } from "./components";
import { HomeScreen } from "./home/HomeScreen";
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
  { id: "home", label: "Accueil" },
  { id: "movies", label: "Films" },
  { id: "series", label: "Séries" },
  { id: "music", label: "Musique" },
  { id: "sources", label: "Sources" },
  { id: "settings", label: "Réglages" },
] as const;

type TabId = (typeof TABS)[number]["id"];

/** The browsing tabs sit together on the left; the setup ones on the right. */
const BROWSE_TABS = 4;

const tabClass =
  "min-h-12 rounded-full px-5 py-1.5 text-tv-md font-semibold text-content-muted " +
  "transition-colors duration-200 hover:text-content " +
  // Selected reads as a soft fill; only focus gets the paper fill, as on every control.
  `${focusRing} aria-selected:bg-content/25 aria-selected:text-content ` +
  "focus:bg-content focus:text-surface aria-selected:focus:bg-content aria-selected:focus:text-surface";

/** A work opened from the home screen: the tab it lives in opens on it. */
interface OpenLink {
  series?: string;
  album?: string;
  /** Remounts the target screen, so the same work can be opened twice in a row. */
  n: number;
}

function renderScreen(
  tab: TabId,
  play: PlayMedia,
  link: OpenLink,
  open: (tab: TabId, link?: Omit<OpenLink, "n">) => void,
) {
  switch (tab) {
    case "home":
      return (
        <HomeScreen
          onPlay={(id) => void play.playMedia(id)}
          onOpenSeries={(id) => open("series", { series: id })}
          onOpenAlbum={(id) => open("music", { album: id })}
          onBrowse={(target) => open(target)}
        />
      );
    case "movies":
      return <MoviesScreen onSelect={(movie) => void play.playMedia(movie.id)} />;
    case "series":
      return (
        <SeriesScreen
          key={link.n}
          openSeriesId={link.series}
          onPlay={(id) => void play.playMedia(id)}
        />
      );
    case "music":
      return (
        <MusicScreen
          key={link.n}
          openAlbumId={link.album}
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
  const [tab, setTab] = useState<TabId>("home");
  const [link, setLink] = useState<OpenLink>({ n: 0 });
  /** Bumped when a work opened from home needs focus handed to its screen. */
  const [handoff, setHandoff] = useState(0);
  const grid = useRovingGrid({ rowLengths: [TABS.length] });
  const panel = useRef<HTMLDivElement>(null);
  const play = usePlayMedia();

  function selectTab(next: TabId) {
    // A refused start belongs to the screen it came from.
    if (next !== tab) {
      play.clearError();
      // Choosing a tab by hand shows its own first screen, not the work home opened last.
      setLink((l) => ({ n: l.n + 1 }));
    }
    setTab(next);
  }

  /** From the home screen: switch tab, and hand focus to the new screen once it is drawn. */
  function open(next: TabId, target: Omit<OpenLink, "n"> = {}) {
    play.clearError();
    setLink((l) => ({ ...target, n: l.n + 1 }));
    setTab(next);
    setHandoff((h) => h + 1);
  }

  // The focused card belonged to the home screen and is gone: without this, focus would
  // fall on <body>, where OK does nothing. A detail screen focuses itself on mount; a grid
  // does not, so its first item is taken.
  useEffect(() => {
    if (handoff === 0) return;
    const frame = requestAnimationFrame(() => {
      const root = panel.current;
      if (root && !root.contains(document.activeElement)) {
        root.querySelector<HTMLElement>('[tabindex="0"]')?.focus();
      }
    });
    return () => cancelAnimationFrame(frame);
  }, [handoff]);

  function onPanelKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    const target = e.target;
    // Inside a dialog the arrows belong to it, even at its top edge.
    if (e.key !== "ArrowUp" || !(target instanceof Element) || target.closest("[aria-modal]")) {
      return;
    }
    // The grid already ran: focus that did not move means the top edge was reached. Back to
    // the selected tab, which may not be the bar's last focused one (a work opened from home).
    if (document.activeElement === target) {
      document.getElementById(`${id}-${tab}`)?.focus();
    }
  }

  const tabs = TABS.map((t, i) => {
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
        className={tabClass}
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
  });

  return (
    <>
      <header className="flex items-center gap-10 px-12 pt-6 pb-2">
        <p className="text-tv-lg font-extrabold tracking-tight whitespace-nowrap">Open Mosaik</p>
        <div role="tablist" aria-label="Écrans" className="flex flex-1 items-center gap-2">
          <div className="flex items-center gap-1 rounded-full bg-surface-raised p-1.5">
            {tabs.slice(0, BROWSE_TABS)}
          </div>
          <div className="ml-auto flex items-center gap-1">{tabs.slice(BROWSE_TABS)}</div>
        </div>
      </header>
      {/* Announced once by `usePlayMedia`: no live region of its own. */}
      {play.error !== null && (
        <p className="px-12 pt-2 pb-4 text-tv-md text-danger">{play.error}</p>
      )}
      <div
        ref={panel}
        role="tabpanel"
        id={`${id}-panel`}
        aria-labelledby={`${id}-${tab}`}
        onKeyDown={onPanelKeyDown}
      >
        {renderScreen(tab, play, link, open)}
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
      <main className="px-12 py-10">
        <p role="alert" className="text-tv-md text-danger">
          {formatError(error)}
        </p>
      </main>
    );
  }
  if (!snapshot) {
    return (
      <main className="px-12 py-10">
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
