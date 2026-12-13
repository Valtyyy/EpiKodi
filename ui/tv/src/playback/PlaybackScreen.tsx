import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { formatError, toAppError, useRovingGrid, useTvApi, type PlaybackState } from "@om/shared";
import { Button, useAnnounce } from "../components";
import { clock, spokenTime } from "./time";

/** Controls over a video fade out after this long without input. */
export const HIDE_AFTER_MS = 5_000;
const SEEK_BACK_S = 10;
const SEEK_FORWARD_S = 30;
const VOLUME_STEP = 10;
const FALLBACK_ERROR = { code: "playback", message: "La lecture a échoué." };

/**
 * Whether the controls are drawn. Only a video that plays hides them: paused, loading, an
 * error and music keep them. Any key or pointer input shows them again. Hidden means
 * invisible, not removed: the focused control stays focused and keeps its name.
 */
function useControlsShown(autoHide: boolean): boolean {
  const [awake, setAwake] = useState(true);
  useEffect(() => {
    if (!autoHide) return;
    let timer: number | undefined;
    let hidden = false;
    const sleep = () => {
      hidden = true;
      setAwake(false);
    };
    const wake = (e: Event) => {
      // The key that brings the controls back does only that: OK would act on a control
      // the user cannot see, an arrow would move to one. Back still stops at once.
      if (hidden && e instanceof KeyboardEvent && e.key !== "Escape") {
        e.preventDefault();
        e.stopPropagation();
      }
      hidden = false;
      setAwake(true);
      window.clearTimeout(timer);
      timer = window.setTimeout(sleep, HIDE_AFTER_MS);
    };
    // Capture on the document: runs before the focused widget and `inputHandler`, and a
    // widget that stops the key cannot leave the controls hidden.
    const events = ["keydown", "pointermove", "pointerdown"] as const;
    events.forEach((type) => document.addEventListener(type, wake, true));
    timer = window.setTimeout(sleep, HIDE_AFTER_MS);
    return () => {
      window.clearTimeout(timer);
      events.forEach((type) => document.removeEventListener(type, wake, true));
      // Back to a state that shows them: pausing must not leave them hidden.
      setAwake(true);
    };
  }, [autoHide]);
  return !autoHide || awake;
}

function progressText(position: number, duration: number | null): string {
  const elapsed = spokenTime(position);
  return duration === null ? elapsed : `${elapsed} sur ${spokenTime(duration)}`;
}

export interface PlaybackScreenProps {
  /** A state that is not idle: the screen exists while a work is opened. */
  state: PlaybackState;
}

/**
 * The playback screen (ARCHITECTURE.md section 5.2, plan A): HTML over the transparent
 * webview while a video plays, a plain now-playing panel for music or any file without a
 * drawn video. Everything is a button on one row, driven by arrows and OK; back stops
 * playback, which returns to the library (focus restoration is `App`'s).
 */
export function PlaybackScreen({ state }: PlaybackScreenProps) {
  const api = useTvApi();
  const announce = useAnnounce();
  const root = useRef<HTMLElement>(null);
  const volumeId = useId();
  const { status, position_ms: position, duration_ms: duration, volume } = state;

  const controls = status === "playing" || status === "paused" || status === "ended";
  const overVideo = controls && state.video_active;
  const shown = useControlsShown(overVideo && status === "playing");
  const grid = useRovingGrid({ rowLengths: [controls ? 6 : 1] });

  const fail = useCallback(
    (e: unknown) => announce(formatError(toAppError(e)), "assertive"),
    [announce],
  );
  const leave = useCallback(() => void api.stop().catch(fail), [api, fail]);
  function run(action: () => Promise<void>, spoken: string) {
    announce(spoken);
    action().catch(fail);
  }

  // The library comes back at once when a file ends; the next episode is #61.
  useEffect(() => {
    if (status === "ended") leave();
  }, [status, leave]);

  const errorText = status === "error" ? formatError(state.error ?? FALLBACK_ERROR) : null;
  useEffect(() => {
    if (errorText !== null) announce(errorText, "assertive");
  }, [errorText, announce]);

  const started = useRef<string | undefined>(undefined);
  const resume = state.resume_from_ms;
  useEffect(() => {
    // A new `play` goes through loading, even of the work already open (from the phone).
    if (status === "loading") started.current = undefined;
    if (status !== "playing" && status !== "paused") return;
    const key = state.media_item_id ?? state.title ?? "";
    if (started.current === key) return;
    started.current = key;
    const resumed = resume === null ? "" : `. Reprise à ${spokenTime(resume)}`;
    announce(`Lecture : ${state.title ?? "média"}${resumed}`);
  }, [status, state.media_item_id, state.title, resume, announce]);

  // The screen opens over the library, and a loading screen turns into the controls:
  // focus goes to the main button unless it already is in here.
  useEffect(() => {
    if (root.current?.contains(document.activeElement)) return;
    root.current?.querySelector<HTMLElement>("[data-primary]")?.focus();
  }, [controls]);

  function onKeyDown(e: KeyboardEvent<HTMLElement>) {
    if (e.defaultPrevented || e.key !== "Escape") return;
    e.preventDefault();
    leave();
  }

  const title = state.title ?? "Lecture";
  const percent =
    duration !== null && duration > 0 ? Math.min(100, Math.round((position / duration) * 100)) : 0;
  const volumeValue = `${volume} %`;

  const header = (
    <header className={overVideo ? "bg-surface/80 p-8" : "text-center"}>
      <h1 className="text-tv-xl">{title}</h1>
      {controls && resume !== null && (
        <p className="text-tv-md text-content-muted">{`Reprise à ${clock(resume)}`}</p>
      )}
    </header>
  );

  let body;
  if (!controls) {
    body = (
      <div className="flex flex-col items-center gap-6">
        {errorText === null ? (
          <p role="status" className="text-tv-md text-content-muted">
            Chargement…
          </p>
        ) : (
          <p className="text-tv-md text-danger">{errorText}</p>
        )}
        <Button data-primary="" onClick={leave} {...grid.getItemProps(0, 0)}>
          Retour
        </Button>
      </div>
    );
  } else {
    body = (
      <div className={`flex flex-col gap-6 ${overVideo ? "bg-surface/80 p-8" : ""}`}>
        <div className="flex items-center gap-6 text-tv-md tabular-nums">
          <span aria-hidden="true">{clock(position)}</span>
          <div
            role="progressbar"
            aria-label="Progression"
            aria-valuemin={duration === null ? undefined : 0}
            aria-valuemax={duration === null ? undefined : Math.round(duration / 1000)}
            aria-valuenow={duration === null ? undefined : Math.round(position / 1000)}
            aria-valuetext={progressText(position, duration)}
            className="h-3 flex-1 rounded-full bg-surface-raised"
          >
            <div className="h-full rounded-full bg-accent" style={{ width: `${percent}%` }} />
          </div>
          <span aria-hidden="true">{duration === null ? "--:--" : clock(duration)}</span>
        </div>
        <div className="flex flex-wrap items-center justify-center gap-3">
          <Button
            data-primary=""
            onClick={() => run(() => api.togglePause(), status === "paused" ? "Lecture" : "Pause")}
            {...grid.getItemProps(0, 0)}
          >
            {status === "paused" ? "Lecture" : "Pause"}
          </Button>
          <Button
            onClick={() =>
              run(
                () => api.seek({ mode: "relative", seconds: -SEEK_BACK_S }),
                `Recul de ${SEEK_BACK_S} secondes`,
              )
            }
            {...grid.getItemProps(0, 1)}
          >
            Reculer 10 s
          </Button>
          <Button
            onClick={() =>
              run(
                () => api.seek({ mode: "relative", seconds: SEEK_FORWARD_S }),
                `Avance de ${SEEK_FORWARD_S} secondes`,
              )
            }
            {...grid.getItemProps(0, 2)}
          >
            Avancer 30 s
          </Button>
          <div role="group" aria-label="Volume" className="flex items-center gap-3">
            <Button
              disabled={volume <= 0}
              aria-describedby={volumeId}
              onClick={() => {
                const next = Math.max(0, volume - VOLUME_STEP);
                run(() => api.setVolume(next), `Volume ${next} %`);
              }}
              {...grid.getItemProps(0, 3)}
            >
              Volume −
            </Button>
            <span id={volumeId} className="min-w-20 text-center text-tv-md tabular-nums">
              {volumeValue}
            </span>
            <Button
              disabled={volume >= 100}
              aria-describedby={volumeId}
              onClick={() => {
                const next = Math.min(100, volume + VOLUME_STEP);
                run(() => api.setVolume(next), `Volume ${next} %`);
              }}
              {...grid.getItemProps(0, 4)}
            >
              Volume +
            </Button>
          </div>
          <Button onClick={leave} {...grid.getItemProps(0, 5)}>
            Arrêter
          </Button>
        </div>
      </div>
    );
  }

  return (
    <main
      ref={root}
      tabIndex={-1}
      aria-label="Lecture en cours"
      data-controls={shown ? "shown" : "hidden"}
      onKeyDown={onKeyDown}
      // Over a video nothing opaque: the panel only exists without one.
      className={`fixed inset-0 z-40 outline-none ${overVideo ? "" : "bg-surface"}`}
    >
      <div
        className={`mx-auto flex h-full flex-col gap-6 transition-opacity ${
          overVideo ? "justify-between" : "max-w-6xl justify-center p-8"
        } ${shown ? "" : "opacity-0"}`}
      >
        {header}
        {body}
      </div>
    </main>
  );
}
