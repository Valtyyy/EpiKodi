import { act, renderHook, waitFor } from "@testing-library/react";
import { TvApiProvider, createFakeApiClient, type PlaybackState } from "@om/shared";
import type { ReactNode } from "react";
import { describe, expect, it } from "vitest";
import { IDLE_PLAYBACK, usePlaybackState } from "./playback";

const playing = (title: string, position_ms = 0): PlaybackState => ({
  ...IDLE_PLAYBACK,
  status: "playing",
  media_item_id: title,
  title,
  kind: "movie",
  position_ms,
  video_active: true,
});

function setup(client: ReturnType<typeof createFakeApiClient>) {
  const wrapper = ({ children }: { children: ReactNode }) => (
    <TvApiProvider client={client}>{children}</TvApiProvider>
  );
  return renderHook(() => usePlaybackState(), { wrapper });
}

const fake = () => createFakeApiClient({ warnings: [], secrets: [], entries: [] });

describe("usePlaybackState", () => {
  it("resyncs from the snapshot when playback started before it subscribed", async () => {
    const client = fake();
    client._emitUiEvent({ type: "playback", state: playing("Alien", 60_000) });

    const { result } = setup(client);

    expect(result.current.status).toBe("idle");
    await waitFor(() => expect(result.current).toEqual(playing("Alien", 60_000)));
  });

  it("then follows the playback events", async () => {
    const client = fake();
    const { result } = setup(client);
    await waitFor(() => expect(result.current).toEqual(IDLE_PLAYBACK));

    act(() => client._emitUiEvent({ type: "playback", state: playing("Alien", 1_000) }));
    expect(result.current.position_ms).toBe(1_000);
    act(() => client._emitUiEvent({ type: "playback", state: IDLE_PLAYBACK }));
    expect(result.current).toEqual(IDLE_PLAYBACK);
  });

  it("keeps an event newer than a snapshot that answers late", async () => {
    const client = fake();
    let answer: (state: PlaybackState) => void = () => undefined;
    client.getPlaybackState = () => new Promise((resolve) => (answer = resolve));
    const { result } = setup(client);

    act(() => client._emitUiEvent({ type: "playback", state: playing("Heat") }));
    await act(async () => answer(playing("Alien")));

    expect(result.current.title).toBe("Heat");
  });

  it("asks for the snapshot only once the listener is registered", async () => {
    const client = fake();
    const subscribe = client.onUiEvent.bind(client);
    let register: () => void = () => undefined;
    client.onUiEvent = (listener) => {
      const ready = new Promise<void>((resolve) => (register = resolve));
      let registered = false;
      void ready.then(() => (registered = true));
      // Like Tauri's `listen`: an event emitted before registration is lost.
      return Object.assign(
        subscribe((event) => {
          if (registered) listener(event);
        }),
        { ready },
      );
    };
    let snapshots = 0;
    const getPlaybackState = client.getPlaybackState.bind(client);
    client.getPlaybackState = () => {
      snapshots += 1;
      return getPlaybackState();
    };
    const { result } = setup(client);

    // Before registration: lost as an event, so only the snapshot can carry it.
    act(() => client._emitUiEvent({ type: "playback", state: playing("Alien") }));
    await act(async () => undefined);
    expect(snapshots).toBe(0);

    await act(async () => register());
    expect(snapshots).toBe(1);
    expect(result.current).toEqual(playing("Alien"));
  });

  it("starts idle when the snapshot fails", async () => {
    const client = fake();
    client.getPlaybackState = () => Promise.reject({ code: "internal", message: "x" });
    const { result } = setup(client);
    await act(async () => undefined);
    expect(result.current).toEqual(IDLE_PLAYBACK);
  });
});
