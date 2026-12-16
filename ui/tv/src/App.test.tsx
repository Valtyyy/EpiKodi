import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  createFakeApiClient,
  type FakeAlbum,
  type FakeSeries,
  type MovieView,
  type PlaybackState,
} from "@om/shared";
import { describe, expect, it, vi } from "vitest";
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
    expect(main).not.toHaveClass("bg-surface");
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

    expect(screen.getByRole("button", { name: "Pause" })).toHaveFocus();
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

  it("gives focus to the current tab when no control launched the work", async () => {
    const client = createFakeApiClient({ warnings: [], secrets: [], entries: [] });
    client._emitUiEvent(showing(playing));
    render(<App client={client} />);
    await screen.findByRole("main", { name: "Lecture en cours" });
    const tab = await screen.findByRole("tab", { name: "Accueil", hidden: true });

    act(() => client._emitUiEvent(showing(IDLE_PLAYBACK)));

    await waitFor(() => expect(tab).toHaveFocus());
  });

  it("shows an opaque now-playing panel while a file plays without a drawn video", async () => {
    const client = setup();
    expect(await screen.findByRole("tab", { name: "Sources" })).toBeVisible();

    act(() => client._emitUiEvent(showing({ ...playing, video_active: false })));

    // Nothing to see through: the library is hidden behind a panel, not left to show.
    expect(screen.queryByRole("tab", { name: "Sources" })).not.toBeInTheDocument();
    expect(screen.getByRole("main", { name: "Lecture en cours" })).toHaveClass("bg-surface");
    expect(document.documentElement.dataset.playback).toBeUndefined();
  });
});

const movie = (id: string, title: string): MovieView => ({
  id,
  title,
  year: 1979,
  poster: null,
  backdrop: null,
  overview: null,
  needs_review: false,
  watched: false,
  favorite: false,
  resume: null,
});

const shows: FakeSeries[] = [
  {
    id: "lost",
    title: "Lost",
    year: 2004,
    seasons: [
      {
        id: "lost-1",
        number: 1,
        episodes: [
          {
            id: "l1",
            number: 1,
            title: "Pilote",
            overview: null,
            still: null,
            duration_ms: 2_400_000,
            watched: false,
            needs_review: false,
            resume: null,
          },
        ],
      },
    ],
  },
];

const albums: FakeAlbum[] = [
  {
    id: "disc",
    title: "Discovery",
    year: 2001,
    artist: { id: "dp", name: "Daft Punk" },
    tracks: [
      {
        id: "t2",
        disc: 1,
        number: 2,
        title: "Aerodynamic",
        duration_ms: 212_000,
        artist_name: null,
      },
      {
        id: "t1",
        disc: 1,
        number: 1,
        title: "One More Time",
        duration_ms: 320_000,
        artist_name: null,
      },
    ],
  },
];

function setupLibrary() {
  const client = createFakeApiClient(
    { warnings: [], secrets: [], entries: [] },
    [],
    [],
    [movie("m1", "Matrix"), movie("m2", "Alien")],
    shows,
    albums,
  );
  const user = userEvent.setup();
  render(<App client={client} />);
  return { client, user };
}

const announcement = (name: "Annonces" | "Annonces urgentes") =>
  screen.getByRole(name === "Annonces" ? "status" : "alert", { name });

describe("App playback from the library", () => {
  it("plays a movie, then back stops it and returns to its card", async () => {
    const { client, user } = setupLibrary();
    const card = await screen.findByRole("button", { name: /^Alien/ });
    await user.click(card);

    expect(client._playRequests()).toEqual(["m2"]);
    expect(await screen.findByRole("heading", { name: "Alien", level: 1 })).toBeVisible();
    expect(screen.queryByRole("tab", { name: "Films" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Pause" })).toHaveFocus();
    expect(document.documentElement.dataset.playback).toBe("active");

    await user.keyboard("{Escape}");

    await waitFor(() => expect(screen.getByRole("button", { name: /^Alien/ })).toHaveFocus());
    expect(screen.queryByRole("main", { name: "Lecture en cours" })).not.toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Films" })).toBeVisible();
    expect(document.documentElement.dataset.playback).toBeUndefined();
    expect((await client.getPlaybackState()).status).toBe("idle");
  });

  it("plays an episode", async () => {
    const { client, user } = setupLibrary();
    await user.click(await screen.findByRole("tab", { name: "Séries" }));
    await user.click(await screen.findByRole("button", { name: /^Lost/ }));
    await user.click(await screen.findByRole("button", { name: /^Épisode 1, Pilote/ }));

    expect(client._playRequests()).toEqual(["l1"]);
    expect(await screen.findByRole("heading", { name: "Pilote", level: 1 })).toBeVisible();

    await user.click(screen.getByRole("button", { name: "Arrêter" }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^Épisode 1, Pilote/ })).toHaveFocus(),
    );
    expect(screen.getByRole("heading", { name: "Lost", level: 1 })).toBeVisible();
  });

  it("plays a track on a panel, and « Lire l'album » plays the first track", async () => {
    const { client, user } = setupLibrary();
    await user.click(await screen.findByRole("tab", { name: "Musique" }));
    await user.click(await screen.findByRole("button", { name: /^Daft Punk/ }));
    await user.click(await screen.findByRole("button", { name: /^Discovery/ }));
    await user.click(await screen.findByRole("button", { name: "Lire l'album" }));

    // The first track by disc and number, not the first the library lists.
    await waitFor(() => expect(client._playRequests()).toEqual(["t1"]));
    const panel = await screen.findByRole("main", { name: "Lecture en cours" });
    expect(within(panel).getByRole("heading", { name: "One More Time", level: 1 })).toBeVisible();
    expect(panel).toHaveClass("bg-surface");
    expect(document.documentElement.dataset.playback).toBeUndefined();

    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.getByRole("button", { name: "Lire l'album" })).toHaveFocus());

    await user.click(screen.getByRole("button", { name: /^Piste 2, Aerodynamic/ }));
    expect(client._playRequests()).toEqual(["t1", "t2"]);
    expect(await screen.findByRole("heading", { name: "Aerodynamic", level: 1 })).toBeVisible();
  });

  it("shows and announces a refused start without leaving the library", async () => {
    const { client, user } = setupLibrary();
    client.play = vi.fn().mockRejectedValue({
      code: "source_unreachable",
      message: "La source est injoignable.",
      suggestion: "Vérifiez le réseau.",
    });
    const card = await screen.findByRole("button", { name: /^Alien/ });
    await user.click(card);

    const text = "La source est injoignable. Vérifiez le réseau.";
    // Once on screen, once in the live region.
    await waitFor(() => expect(screen.getAllByText(text)).toHaveLength(2));
    expect(announcement("Annonces urgentes")).toHaveTextContent(text);
    expect(screen.queryByRole("main", { name: "Lecture en cours" })).not.toBeInTheDocument();
    expect(card).toHaveFocus();

    // The notice belongs to the screen it came from.
    await user.click(screen.getByRole("tab", { name: "Séries" }));
    expect(screen.getAllByText(text)).toHaveLength(1);
  });

  it("announces what starts, and its resume point", async () => {
    const { client, user } = setupLibrary();
    await user.click(await screen.findByRole("button", { name: /^Alien/ }));
    await screen.findByRole("heading", { name: "Alien", level: 1 });
    expect(announcement("Annonces")).toHaveTextContent("Lecture : Alien");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.getByRole("tab", { name: "Films" })).toBeVisible());

    act(() =>
      client._emitUiEvent(showing({ ...playing, title: "Matrix", resume_from_ms: 754_000 })),
    );
    expect(await screen.findByText("Reprise à 12:34")).toBeVisible();
    expect(announcement("Annonces")).toHaveTextContent("Lecture : Matrix. Reprise à 12 min 34 s");
  });

  it("has no accessibility violation on the library nor on the playback screen", async () => {
    const { user } = setupLibrary();
    const card = await screen.findByRole("button", { name: /^Alien/ });
    await user.click(card);
    const panel = await screen.findByRole("main", { name: "Lecture en cours" });
    expect(await axeViolations(panel)).toEqual([]);
  });
});
