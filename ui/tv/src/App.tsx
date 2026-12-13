import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import {
  TvApiProvider,
  formatError,
  useRovingGrid,
  type SettingsSnapshot,
  type TvApiClient,
} from "@om/shared";
import { usePlaybackActive } from "./api/playback";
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
import { FirstRunWizard } from "./wizard/FirstRunWizard";

const tauriClient = createTauriApiClient();

function needsWizard(snapshot: SettingsSnapshot): boolean {
  const entry = snapshot.entries.find((e) => e.descriptor.key === FIRST_RUN_KEY);
  return entry?.value.type === "bool" && !entry.value.value;
}

const TABS = [
  { id: "movies", label: "Films", Screen: MoviesScreen },
  { id: "series", label: "Séries", Screen: SeriesScreen },
  { id: "music", label: "Musique", Screen: MusicScreen },
  { id: "sources", label: "Sources", Screen: SourcesScreen },
  { id: "settings", label: "Réglages", Screen: SettingsScreen },
] as const;

type TabId = (typeof TABS)[number]["id"];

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
  const current = TABS.find((t) => t.id === tab) ?? TABS[0];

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
              onClick={() => setTab(t.id)}
              onFocus={() => {
                item.onFocus();
                setTab(t.id);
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
      <div
        ref={panel}
        role="tabpanel"
        id={`${id}-panel`}
        aria-labelledby={`${id}-${current.id}`}
        onKeyDown={onPanelKeyDown}
      >
        <current.Screen />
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
 * During playback the screens stay mounted but hidden, so that they come back as they
 * were; the page is then transparent over the video. The playback controls are #64.
 *
 * Hiding does not move focus: OK on the remote would click the invisible control that
 * kept it (`inputHandler` acts on `activeElement`). So the screens are also `inert`,
 * focus goes to the playback area, and comes back to that control afterwards.
 */
function Screens() {
  const playing = usePlaybackActive();
  const player = useRef<HTMLElement>(null);

  useEffect(() => {
    if (!playing) return;
    const focused = document.activeElement;
    const previous = focused instanceof HTMLElement && focused !== document.body ? focused : null;
    player.current?.focus();
    return () => {
      if (previous?.isConnected) previous.focus();
    };
  }, [playing]);

  return (
    <>
      <div hidden={playing} inert={playing}>
        <Root />
      </div>
      {playing && (
        <main ref={player} tabIndex={-1} aria-label="Lecture en cours" className="outline-none" />
      )}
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
