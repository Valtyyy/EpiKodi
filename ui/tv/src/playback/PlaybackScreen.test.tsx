import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  TvApiProvider,
  createFakeApiClient,
  createInputHandler,
  type PlaybackState,
} from "@om/shared";
import { afterEach, describe, expect, it, vi } from "vitest";
import { IDLE_PLAYBACK, usePlaybackState } from "../api/playback";
import { AnnouncerProvider } from "../components";
import { axeViolations } from "../test/axe";
import { HIDE_AFTER_MS, PlaybackScreen } from "./PlaybackScreen";

const movie: PlaybackState = {
  ...IDLE_PLAYBACK,
  status: "playing",
  media_item_id: "m1",
  title: "Alien",
  kind: "movie",
  position_ms: 724_000,
  duration_ms: 5_520_000,
  volume: 80,
  video_active: true,
};
const track: PlaybackState = {
  ...movie,
  media_item_id: "t1",
  title: "One More Time",
  kind: "track",
  position_ms: 65_000,
  duration_ms: 320_000,
  video_active: false,
};

function Harness() {
  const state = usePlaybackState();
  return state.status === "idle" ? null : <PlaybackScreen state={state} />;
}

function setup(initial: PlaybackState = movie) {
  const client = createFakeApiClient({ warnings: [], secrets: [], entries: [] });
  const user = userEvent.setup();
  const utils = render(
    <TvApiProvider client={client}>
      <AnnouncerProvider>
        <Harness />
      </AnnouncerProvider>
    </TvApiProvider>,
  );
  const show = (state: PlaybackState) =>
    act(() => client._emitUiEvent({ type: "playback", state }));
  show(initial);
  return { client, user, show, ...utils };
}

const main = () => screen.getByRole("main", { name: "Lecture en cours" });
const button = (name: string) => screen.getByRole("button", { name });
const polite = () => screen.getByRole("status", { name: "Annonces" });
const urgent = () => screen.getByRole("alert", { name: "Annonces urgentes" });

afterEach(() => vi.useRealTimers());

describe("PlaybackScreen controls", () => {
  it("shows the work, its progress and the controls, with focus on pause", async () => {
    setup();
    expect(screen.getByRole("heading", { name: "Alien", level: 1 })).toBeInTheDocument();
    const bar = screen.getByRole("progressbar", { name: "Progression" });
    expect(bar).toHaveAttribute("aria-valuetext", "12 min 4 s sur 1 h 32");
    expect(bar).toHaveAttribute("aria-valuenow", "724");
    expect(bar).toHaveAttribute("aria-valuemax", "5520");
    expect(screen.getByText("12:04")).toBeInTheDocument();
    expect(screen.getByText("1:32:00")).toBeInTheDocument();
    expect(screen.getByText("80 %")).toBeInTheDocument();
    expect(button("Pause")).toHaveFocus();
    expect(document.querySelector("video, audio")).toBeNull();
    expect(await axeViolations(main())).toEqual([]);
  });

  it("tells the elapsed time alone when the duration is unknown", () => {
    setup({ ...movie, duration_ms: null });
    const bar = screen.getByRole("progressbar", { name: "Progression" });
    expect(bar).toHaveAttribute("aria-valuetext", "12 min 4 s");
    expect(bar).not.toHaveAttribute("aria-valuenow");
    expect(screen.getByText("--:--")).toBeInTheDocument();
  });

  it("toggles pause on OK and announces it", async () => {
    const { client, user, show } = setup();
    const toggle = vi.spyOn(client, "togglePause");

    await user.keyboard("{Enter}");
    expect(toggle).toHaveBeenCalledTimes(1);
    expect(polite()).toHaveTextContent("Pause");
    expect(await screen.findByRole("button", { name: "Lecture" })).toHaveFocus();

    await user.keyboard("{Enter}");
    expect(toggle).toHaveBeenCalledTimes(2);
    expect(polite()).toHaveTextContent("Lecture");
    show({ ...movie, status: "paused" });
    expect(button("Lecture")).toBeInTheDocument();
  });

  it("reaches seek, volume and stop with the arrows", async () => {
    const { client, user } = setup();
    const seek = vi.spyOn(client, "seek");
    const volume = vi.spyOn(client, "setVolume");
    const stop = vi.spyOn(client, "stop");

    await user.keyboard("{ArrowRight}");
    expect(button("Reculer 10 s")).toHaveFocus();
    await user.keyboard("{Enter}");
    expect(seek).toHaveBeenLastCalledWith({ mode: "relative", seconds: -10 });
    expect(polite()).toHaveTextContent("Recul de 10 secondes");

    await user.keyboard("{ArrowRight}{Enter}");
    expect(seek).toHaveBeenLastCalledWith({ mode: "relative", seconds: 30 });
    expect(polite()).toHaveTextContent("Avance de 30 secondes");

    await user.keyboard("{ArrowRight}");
    expect(button("Volume −")).toHaveFocus();
    expect(button("Volume −")).toHaveAccessibleDescription("80 %");
    await user.keyboard("{Enter}");
    expect(volume).toHaveBeenLastCalledWith(70);
    expect(polite()).toHaveTextContent("Volume 70 %");
    expect(await screen.findByText("70 %")).toBeInTheDocument();

    await user.keyboard("{ArrowRight}{Enter}");
    expect(volume).toHaveBeenLastCalledWith(80);

    await user.keyboard("{ArrowRight}");
    expect(button("Arrêter")).toHaveFocus();
    await user.keyboard("{Enter}");
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("does not go past the volume bounds", async () => {
    const { client, user, show } = setup({ ...movie, volume: 100 });
    const volume = vi.spyOn(client, "setVolume");
    expect(button("Volume +")).toHaveAttribute("aria-disabled", "true");
    await user.click(button("Volume +"));
    expect(volume).not.toHaveBeenCalled();
    show({ ...movie, volume: 0 });
    expect(button("Volume −")).toHaveAttribute("aria-disabled", "true");
  });

  it("stops on back", async () => {
    const { client, user } = setup();
    const stop = vi.spyOn(client, "stop");
    await user.keyboard("{ArrowRight}{Escape}");
    expect(stop).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("main")).not.toBeInTheDocument();
  });

  it("announces a command the backend refuses", async () => {
    const { client, user } = setup();
    client.togglePause = () =>
      Promise.reject({ code: "not_playing", message: "Rien n'est en lecture." });
    await user.keyboard("{Enter}");
    expect(await screen.findByText("Rien n'est en lecture.")).toBeInTheDocument();
    expect(urgent()).toHaveTextContent("Rien n'est en lecture.");
  });

  it("goes back to the library by itself when the file ends", () => {
    const { client, show } = setup();
    const stop = vi.spyOn(client, "stop");
    show({ ...movie, status: "ended", position_ms: 5_520_000 });
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("announces the same work again when it is played anew", () => {
    const { show } = setup();
    expect(polite()).toHaveTextContent("Lecture : Alien");
    show({ ...movie, status: "loading", resume_from_ms: 754_000 });
    show({ ...movie, resume_from_ms: 754_000 });
    expect(polite()).toHaveTextContent("Lecture : Alien. Reprise à 12 min 34 s");
  });

  it("tells where playback resumes from", () => {
    setup({ ...movie, resume_from_ms: 754_000 });
    expect(screen.getByText("Reprise à 12:34")).toBeInTheDocument();
    expect(polite()).toHaveTextContent("Lecture : Alien. Reprise à 12 min 34 s");
  });

  it("shows no resume notice for a start from the beginning", () => {
    setup();
    expect(screen.queryByText(/Reprise/)).not.toBeInTheDocument();
    expect(polite()).toHaveTextContent("Lecture : Alien");
  });
});

describe("PlaybackScreen loading and error", () => {
  it("shows loading with a way back, then the controls once playing", async () => {
    const { client, user, show } = setup({ ...IDLE_PLAYBACK, status: "loading", title: "Alien" });
    expect(screen.getByRole("heading", { name: "Alien", level: 1 })).toBeInTheDocument();
    expect(screen.getByRole("status", { name: "" })).toHaveTextContent("Chargement…");
    expect(button("Retour")).toHaveFocus();
    expect(await axeViolations(main())).toEqual([]);

    show(movie);
    expect(button("Pause")).toHaveFocus();
    expect(screen.queryByRole("button", { name: "Retour" })).not.toBeInTheDocument();

    show({ ...IDLE_PLAYBACK, status: "loading", title: "Heat" });
    const stop = vi.spyOn(client, "stop");
    await user.keyboard("{Escape}");
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("shows the error with its suggestion, announces it and offers to go back", async () => {
    const { client, user } = setup({
      ...IDLE_PLAYBACK,
      status: "error",
      title: "Alien",
      error: {
        code: "decode",
        message: "Fichier illisible.",
        suggestion: "Essayez un autre fichier.",
      },
    });
    expect(within(main()).getByText("Fichier illisible. Essayez un autre fichier.")).toBeVisible();
    expect(urgent()).toHaveTextContent("Fichier illisible. Essayez un autre fichier.");
    expect(button("Retour")).toHaveFocus();
    expect(await axeViolations(main())).toEqual([]);

    const stop = vi.spyOn(client, "stop");
    await user.keyboard("{Enter}");
    expect(stop).toHaveBeenCalledTimes(1);
  });
});

describe("PlaybackScreen auto-hide", () => {
  const hidden = () => main().dataset.controls === "hidden";

  it("hides the controls over a playing video, keeps focus, and any input brings them back", () => {
    vi.useFakeTimers();
    setup();
    expect(hidden()).toBe(false);

    act(() => void vi.advanceTimersByTime(HIDE_AFTER_MS - 1));
    expect(hidden()).toBe(false);
    act(() => void vi.advanceTimersByTime(1));
    expect(hidden()).toBe(true);
    // Invisible, not removed: still named and focused.
    expect(button("Pause")).toHaveFocus();
    expect(main()).toContainElement(button("Pause"));

    // Not user-event: its async wrapper waits on a timer that fake timers never fire.
    // The key that wakes them does nothing else: focus does not move to an unseen control.
    fireEvent.keyDown(button("Pause"), { key: "ArrowRight" });
    expect(hidden()).toBe(false);
    expect(button("Pause")).toHaveFocus();
    fireEvent.keyDown(button("Pause"), { key: "ArrowRight" });
    expect(button("Reculer 10 s")).toHaveFocus();

    act(() => void vi.advanceTimersByTime(HIDE_AFTER_MS));
    expect(hidden()).toBe(true);
    fireEvent.pointerMove(document.body);
    expect(hidden()).toBe(false);
    // Input keeps them for another full delay.
    act(() => void vi.advanceTimersByTime(HIDE_AFTER_MS - 1));
    expect(hidden()).toBe(false);
  });

  it("does not act on the hidden focused control with the key that shows them", () => {
    vi.useFakeTimers();
    const { client } = setup();
    const toggle = vi.spyOn(client, "togglePause");
    // The TV's OK path: Enter on the document clicks the focused element.
    const input = createInputHandler(document, { move: () => false });
    act(() => void vi.advanceTimersByTime(HIDE_AFTER_MS));

    fireEvent.keyDown(button("Pause"), { key: "Enter" });
    expect(hidden()).toBe(false);
    expect(toggle).not.toHaveBeenCalled();

    fireEvent.keyDown(button("Pause"), { key: "Enter" });
    expect(toggle).toHaveBeenCalledTimes(1);
    input.destroy();
  });

  it("still stops on back while they are hidden", () => {
    vi.useFakeTimers();
    const { client } = setup();
    const stop = vi.spyOn(client, "stop");
    act(() => void vi.advanceTimersByTime(HIDE_AFTER_MS));

    fireEvent.keyDown(button("Pause"), { key: "Escape" });
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("shows them again when paused, and hides them again on resuming", () => {
    vi.useFakeTimers();
    const { show } = setup();
    act(() => void vi.advanceTimersByTime(HIDE_AFTER_MS));
    expect(hidden()).toBe(true);

    show({ ...movie, status: "paused" });
    expect(hidden()).toBe(false);
    act(() => void vi.advanceTimersByTime(10 * HIDE_AFTER_MS));
    expect(hidden()).toBe(false);

    show(movie);
    expect(hidden()).toBe(false);
    act(() => void vi.advanceTimersByTime(HIDE_AFTER_MS));
    expect(hidden()).toBe(true);
  });

  it("never hides them for music", () => {
    vi.useFakeTimers();
    setup(track);
    act(() => void vi.advanceTimersByTime(10 * HIDE_AFTER_MS));
    expect(hidden()).toBe(false);
  });
});

describe("PlaybackScreen music panel", () => {
  it("is a plain panel with title, progress and controls, not a transparent overlay", async () => {
    setup(track);
    expect(screen.getByRole("heading", { name: "One More Time", level: 1 })).toBeInTheDocument();
    expect(screen.getByRole("progressbar", { name: "Progression" })).toHaveAttribute(
      "aria-valuetext",
      "1 min 5 s sur 5 min 20 s",
    );
    expect(main()).toHaveClass("bg-surface");
    expect(button("Pause")).toHaveFocus();
    expect(await axeViolations(main())).toEqual([]);
  });

  it("lets the video through for a movie", () => {
    setup();
    expect(main()).not.toHaveClass("bg-surface");
  });
});
