import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  TvApiProvider,
  createFakeApiClient,
  type FakeAlbum,
  type SettingsSnapshot,
  type TrackView,
} from "@om/shared";
import { describe, expect, it, vi } from "vitest";
import { AnnouncerProvider } from "../components";
import { axeViolations } from "../test/axe";
import { MusicScreen } from "./MusicScreen";

const empty: SettingsSnapshot = { entries: [], secrets: [], warnings: [] };

const track = (
  id: string,
  title: string,
  number: number | null,
  extra: Partial<TrackView> = {},
): TrackView => ({
  id,
  disc: number === null ? null : 1,
  number,
  title,
  duration_ms: 225_000,
  artist_name: null,
  ...extra,
});

const daftPunk = { id: "dp", name: "Daft Punk" };

// Discovery has a cover; Homework has none. « Hits » is a compilation, so only the albums
// view reaches it.
function library(): FakeAlbum[] {
  return [
    {
      id: "disc",
      title: "Discovery",
      year: 2001,
      cover: "a".repeat(64),
      artist: daftPunk,
      tracks: [
        track("t3", "Digital Love", 3),
        track("t1", "One More Time", 1, { duration_ms: 320_000 }),
        track("t2", "Aerodynamic", 2, { duration_ms: null }),
        track("t9", "Sans numéro", null),
      ],
    },
    {
      id: "home",
      title: "Homework",
      year: 1997,
      artist: daftPunk,
      tracks: [track("h1", "Revolution 909", 1)],
    },
    {
      id: "moon",
      title: "Moon Safari",
      year: null,
      artist: { id: "air", name: "Air" },
      tracks: [track("m1", "La femme d'argent", 1)],
    },
    {
      id: "hits",
      title: "Hits",
      year: 2005,
      artist: null,
      tracks: [track("x1", "Da Funk", 1, { artist_name: "Daft Punk" })],
    },
  ];
}

function setup(
  albums: FakeAlbum[] = library(),
  handlers: { onPlayAlbum?: (id: string) => void; onPlayTrack?: (id: string) => void } = {},
) {
  const client = createFakeApiClient(empty, [], [], [], [], albums);
  const user = userEvent.setup();
  const utils = render(
    <TvApiProvider client={client}>
      <AnnouncerProvider>
        <MusicScreen {...handlers} />
      </AnnouncerProvider>
    </TvApiProvider>,
  );
  return { client, user, ...utils };
}

const announcements = () => screen.getByRole("status", { name: "Annonces" });
const artistGrid = () => screen.findByRole("list", { name: "Artistes" });
const albumGrid = () => screen.findByRole("list", { name: "Albums" });
const trackList = () => screen.findByRole("list", { name: "Pistes" });

type User = ReturnType<typeof userEvent.setup>;

async function openArtist(user: User, name: RegExp) {
  await artistGrid();
  await user.click(screen.getByRole("button", { name }));
  await screen.findByRole("list", { name: /^Albums de / });
}

async function openAlbum(user: User, name: RegExp) {
  await user.click(screen.getByRole("button", { name }));
  await trackList();
}

describe("MusicScreen grids", () => {
  it("lists the artists with their counts, and a cover only when one is stored", async () => {
    setup();
    await artistGrid();
    expect(screen.getByRole("heading", { name: "Musique", level: 1 })).toBeInTheDocument();
    const cards = within(screen.getByRole("list", { name: "Artistes" })).getAllByRole("button");
    // The compilation has no artist: it is not listed here.
    expect(cards.map((c) => c.textContent)).toEqual([
      "Air 1 album · 1 piste",
      "Daft Punk 2 albums · 5 pistes",
    ]);
    expect(cards[0].querySelector("img")).toBeNull();
    expect(cards[1].querySelector("img")?.getAttribute("src")).toBe(
      `artwork://localhost/${"a".repeat(64)}`,
    );
    expect(screen.getByText("2 artistes")).toBeInTheDocument();
  });

  it("switches to the albums, compilations included, and announces it", async () => {
    const { user } = setup();
    await artistGrid();
    await user.click(screen.getByRole("button", { name: "Albums" }));
    await albumGrid();
    const cards = within(screen.getByRole("list", { name: "Albums" })).getAllByRole("button");
    expect(cards.map((c) => c.textContent)).toEqual([
      "Discovery Daft Punk · 2001",
      "Hits Artistes divers · 2005",
      "Homework Daft Punk · 1997",
      "Moon Safari Air",
    ]);
    expect(screen.getByRole("button", { name: "Albums" })).toHaveAttribute("aria-pressed", "true");
    await waitFor(() => expect(announcements()).toHaveTextContent("Albums, 4 albums"));
  });

  it("cycles the album sort and announces it with the count", async () => {
    const { user, client } = setup();
    await artistGrid();
    await user.click(screen.getByRole("button", { name: "Albums" }));
    await albumGrid();
    await user.click(screen.getByRole("button", { name: /^Tri :/ }));
    await waitFor(() =>
      expect(announcements()).toHaveTextContent(
        "Tri : année, des plus récents aux plus anciens, 4 albums",
      ),
    );
    expect(client._albumRequests().slice(-1)[0]).toMatchObject({ sort: "year", order: "desc" });
    const titles = within(screen.getByRole("list", { name: "Albums" }))
      .getAllByRole("button")
      .map((c) => c.textContent);
    // Unknown years last.
    expect(titles).toEqual([
      "Hits Artistes divers · 2005",
      "Discovery Daft Punk · 2001",
      "Homework Daft Punk · 1997",
      "Moon Safari Air",
    ]);
  });

  it("shows an empty state, and has no accessibility violations", async () => {
    const { container } = setup([]);
    expect(await screen.findByText(/Aucune musique pour le moment/)).toBeInTheDocument();
    expect(await axeViolations(container)).toEqual([]);
  });

  it("has no accessibility violations on the artist grid", async () => {
    const { container } = setup();
    await artistGrid();
    expect(await axeViolations(container)).toEqual([]);
  });
});

describe("MusicScreen artist and album", () => {
  it("opens an artist's albums, then an album with its ordered tracks", async () => {
    const { user, container } = setup();
    await openArtist(user, /^Daft Punk/);
    expect(screen.getByRole("heading", { name: "Daft Punk", level: 1 })).toBeInTheDocument();
    const albums = within(screen.getByRole("list", { name: "Albums de Daft Punk" }))
      .getAllByRole("button")
      .map((c) => c.textContent);
    // The artist is the heading: not repeated on each card.
    expect(albums).toEqual(["Discovery 2001", "Homework 1997"]);

    await openAlbum(user, /^Discovery/);
    expect(screen.getByRole("heading", { name: "Discovery", level: 1 })).toBeInTheDocument();
    expect(screen.getByText("Daft Punk")).toBeInTheDocument();
    expect(screen.getByText("2001 · 4 pistes · 12 min 50")).toBeInTheDocument();
    const names = within(screen.getByRole("list", { name: "Pistes" }))
      .getAllByRole("button")
      .map((b) => b.getAttribute("aria-label"));
    expect(names).toEqual([
      "Piste 1, One More Time, 5 min 20",
      "Piste 2, Aerodynamic",
      "Piste 3, Digital Love, 3 min 45",
      "Sans numéro, 3 min 45",
    ]);
    expect(await axeViolations(container)).toEqual([]);
  });

  it("shows a placeholder where an album has no cover, and the cover when it has one", async () => {
    const { user } = setup();
    await openArtist(user, /^Daft Punk/);
    await openAlbum(user, /^Homework/);
    expect(screen.getByTestId("cover-placeholder")).toBeInTheDocument();
    await user.keyboard("{Escape}");
    await screen.findByRole("list", { name: /^Albums de / });
    await openAlbum(user, /^Discovery/);
    expect(screen.queryByTestId("cover-placeholder")).toBeNull();
    expect(document.querySelector("header img")?.getAttribute("src")).toBe(
      `artwork://localhost/${"a".repeat(64)}`,
    );
  });

  it("names the disc on a multi-disc album and the artist of a compilation's track", async () => {
    const albums = library();
    albums[0].tracks.push(track("t20", "Bonus", 1, { disc: 2 }));
    const { user } = setup(albums);
    await openArtist(user, /^Daft Punk/);
    await openAlbum(user, /^Discovery/);
    const names = within(screen.getByRole("list", { name: "Pistes" }))
      .getAllByRole("button")
      .map((b) => b.getAttribute("aria-label"));
    expect(names).toContain("Disque 2, piste 1, Bonus, 3 min 45");
    expect(names).toContain("Disque 1, piste 3, Digital Love, 3 min 45");
  });

  it("puts focus on « Lire l'album » and calls the play handlers", async () => {
    const onPlayAlbum = vi.fn();
    const onPlayTrack = vi.fn();
    const { user } = setup(library(), { onPlayAlbum, onPlayTrack });
    await openArtist(user, /^Daft Punk/);
    await openAlbum(user, /^Discovery/);
    const play = screen.getByRole("button", { name: "Lire l'album" });
    await waitFor(() => expect(play).toHaveFocus());
    await user.keyboard("{Enter}");
    expect(onPlayAlbum).toHaveBeenCalledWith("disc");
    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("button", { name: /^Piste 1, One More Time/ })).toHaveFocus();
    await user.keyboard("{Enter}");
    expect(onPlayTrack).toHaveBeenCalledWith("t1");
  });

  it("does nothing on OK when no player is wired yet", async () => {
    const { user } = setup();
    await openArtist(user, /^Air/);
    await openAlbum(user, /^Moon Safari/);
    await user.click(screen.getByRole("button", { name: "Lire l'album" }));
    await user.click(screen.getByRole("button", { name: /^Piste 1/ }));
    expect(screen.getByRole("heading", { name: "Moon Safari", level: 1 })).toBeInTheDocument();
  });

  it("goes back album, artist, artists with focus on the card it left", async () => {
    const { user } = setup();
    await openArtist(user, /^Daft Punk/);
    await openAlbum(user, /^Homework/);
    expect(screen.getByRole("button", { name: "Retour à Daft Punk" })).toBeInTheDocument();
    await user.keyboard("{Escape}");
    await screen.findByRole("list", { name: /^Albums de / });
    await waitFor(() => expect(screen.getByRole("button", { name: /^Homework/ })).toHaveFocus());
    // Homework is the second album: the position is restored, not just the first card.
    await user.keyboard("{ArrowLeft}");
    expect(screen.getByRole("button", { name: /^Discovery/ })).toHaveFocus();

    await user.click(screen.getByRole("button", { name: "Retour aux artistes" }));
    await artistGrid();
    await waitFor(() => expect(screen.getByRole("button", { name: /^Daft Punk/ })).toHaveFocus());
    await user.keyboard("{ArrowLeft}");
    expect(screen.getByRole("button", { name: /^Air/ })).toHaveFocus();
  });

  it("opens an album from the albums grid and comes back to it with the mode and sort kept", async () => {
    const { user } = setup();
    await artistGrid();
    await user.click(screen.getByRole("button", { name: "Albums" }));
    await albumGrid();
    await user.click(screen.getByRole("button", { name: /^Tri :/ }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^Tri : Année \(récents/ })).toBeInTheDocument(),
    );
    await openAlbum(user, /^Hits/);
    expect(screen.getByText("Artistes divers")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Retour aux albums" })).toBeInTheDocument();
    await user.keyboard("{Escape}");
    await albumGrid();
    expect(screen.getByRole("button", { name: /^Tri : Année \(récents/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Albums" })).toHaveAttribute("aria-pressed", "true");
    await waitFor(() => expect(screen.getByRole("button", { name: /^Hits/ })).toHaveFocus());
  });

  it("reports an album that cannot be loaded, and still goes back", async () => {
    const { user, client } = setup();
    await openArtist(user, /^Daft Punk/);
    client._failMusic({ code: "storage", message: "Base illisible." });
    await user.click(screen.getByRole("button", { name: /^Discovery/ }));
    expect(await screen.findByText("Base illisible.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Retour à Daft Punk" })).toHaveFocus();
    await user.keyboard("{Escape}");
    await screen.findByRole("list", { name: /^Albums de / });
  });
});
