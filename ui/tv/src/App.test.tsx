import { act, render, screen, waitFor } from "@testing-library/react";
import { createFakeApiClient, type PlaybackState } from "@om/shared";
import { describe, expect, it } from "vitest";
import App from "./App";
import { IDLE_PLAYBACK } from "./api/playback";
import { axeViolations } from "./test/axe";

const playing: PlaybackState = {
  ...IDLE_PLAYBACK,
  status: "playing",
  media_item_id: "m1",
  title: "Alien",
  kind: "movie",
  video_active: true,
};
const showing = (state: PlaybackState) => ({ type: "playback" as const, state });

function setup() {
  const client = createFakeApiClient({ warnings: [], secrets: [], entries: [] });
  render(<App client={client} />);
  return client;
}

describe("App during playback", () => {
  it("hides the screens and turns the page transparent while a file is open", async () => {
    const client = setup();
    expect(await screen.findByRole("tab", { name: "Sources" })).toBeVisible();
    expect(document.documentElement.dataset.playback).toBeUndefined();

    act(() => client._emitUiEvent(showing(playing)));

    expect(screen.queryByRole("tab", { name: "Sources" })).not.toBeInTheDocument();
    const main = screen.getByRole("main", { name: "Lecture en cours" });
    expect(document.documentElement.dataset.playback).toBe("active");
    expect(await axeViolations(main)).toEqual([]);

    act(() => client._emitUiEvent(showing(IDLE_PLAYBACK)));

    expect(screen.getByRole("tab", { name: "Sources" })).toBeVisible();
    expect(screen.queryByRole("main", { name: "Lecture en cours" })).not.toBeInTheDocument();
    expect(document.documentElement.dataset.playback).toBeUndefined();
  });

  it("takes focus away from the hidden screens and gives it back afterwards", async () => {
    const client = setup();
    const tab = await screen.findByRole("tab", { name: "Sources" });
    act(() => tab.focus());
    expect(tab).toHaveFocus();

    act(() => client._emitUiEvent(showing(playing)));

    expect(screen.getByRole("main", { name: "Lecture en cours" })).toHaveFocus();
    expect(tab.closest("[inert]")).not.toBeNull();

    act(() => client._emitUiEvent(showing(IDLE_PLAYBACK)));

    await waitFor(() => expect(tab).toHaveFocus());
    expect(tab.closest("[inert]")).toBeNull();
  });

  it("is already transparent when it loads while a video plays", async () => {
    const client = createFakeApiClient({ warnings: [], secrets: [], entries: [] });
    // Before the page subscribes: only the snapshot can tell.
    client._emitUiEvent(showing(playing));
    render(<App client={client} />);

    expect(await screen.findByRole("main", { name: "Lecture en cours" })).toBeInTheDocument();
    expect(document.documentElement.dataset.playback).toBe("active");
  });

  it("stays opaque while a file plays without a drawn video", async () => {
    const client = setup();
    expect(await screen.findByRole("tab", { name: "Sources" })).toBeVisible();

    act(() => client._emitUiEvent(showing({ ...playing, video_active: false })));

    expect(screen.getByRole("tab", { name: "Sources" })).toBeVisible();
    expect(document.documentElement.dataset.playback).toBeUndefined();
  });
});
