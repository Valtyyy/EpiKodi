import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  TvApiProvider,
  createFakeApiClient,
  type FakeAlbum,
  type FakeSeries,
  type MovieView,
  type SettingsSnapshot,
} from "@om/shared";
import { describe, expect, it, vi } from "vitest";
import { AnnouncerProvider } from "../components";
import { axeViolations } from "../test/axe";
import { HomeScreen, type HomeScreenProps } from "./HomeScreen";

const empty: SettingsSnapshot = { entries: [], secrets: [], warnings: [] };

const movie = (id: string, title: string, extra: Partial<MovieView> = {}): MovieView => ({
  id,
  title,
  year: 2020,
  poster: null,
  backdrop: null,
  overview: null,
  needs_review: false,
  watched: false,
  favorite: false,
  resume: null,
  ...extra,
});

// In the order they entered the library: Cargo is the latest addition.
const movies = [
  movie("m1", "Les Heures bleues", {
    backdrop: "b".repeat(64),
    overview: "Une chef d'orchestre perd l'ouïe.",
    resume: { position_ms: 1_740_000, duration_ms: 6_060_000 },
  }),
  movie("m2", "Sous la neige", { poster: "p".repeat(64) }),
  movie("m3", "Cargo", { backdrop: "c".repeat(64), overview: "À la dérive." }),
];

const shows: FakeSeries[] = [
  {
    id: "s1",
    title: "Brigade du port",
    year: 2023,
    seasons: [
      {
        id: "s1-1",
        number: 1,
        episodes: [
          {
            id: "e1",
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
    id: "a1",
    title: "Rivages",
    year: 2021,
    artist: null,
    tracks: [
      {
        id: "t1",
        title: "Marée",
        disc: null,
        number: 1,
        duration_ms: 200_000,
        artist_name: null,
      },
    ],
  },
];

function setup(
  props: HomeScreenProps = {},
  library: { movies?: MovieView[]; shows?: FakeSeries[]; albums?: FakeAlbum[] } = {
    movies,
    shows,
    albums,
  },
  prepare?: (client: ReturnType<typeof createFakeApiClient>) => void,
) {
  const client = createFakeApiClient(
    empty,
    [],
    [],
    library.movies ?? [],
    library.shows ?? [],
    library.albums ?? [],
  );
  prepare?.(client);
  const user = userEvent.setup();
  const utils = render(
    <TvApiProvider client={client}>
      <AnnouncerProvider>
        <HomeScreen {...props} />
      </AnnouncerProvider>
    </TvApiProvider>,
  );
  return { client, user, ...utils };
}

const shelf = (name: string) => screen.findByRole("list", { name });
const cardNames = async (name: string) =>
  within(await shelf(name))
    .getAllByRole("button")
    .map((c) => c.textContent);

describe("HomeScreen", () => {
  it("puts the last work left off on the billboard, with « Reprendre » and what is left", async () => {
    const onPlay = vi.fn();
    const { user } = setup({ onPlay });
    const billboard = await screen.findByRole("region", { name: "Les Heures bleues" });
    expect(within(billboard).getByText("2020 · 1 h 12 restantes")).toBeInTheDocument();
    expect(within(billboard).getByText("Une chef d'orchestre perd l'ouïe.")).toBeInTheDocument();

    await user.click(within(billboard).getByRole("button", { name: "Reprendre" }));
    expect(onPlay).toHaveBeenCalledWith("m1");
  });

  it("falls back to the latest addition with a backdrop when nothing is started", async () => {
    setup({}, { movies: movies.map((m) => ({ ...m, resume: null })) });
    const billboard = await screen.findByRole("region", { name: "Cargo" });
    expect(within(billboard).getByRole("button", { name: "Lecture" })).toBeInTheDocument();
  });

  it("shows the shelves: started works, latest films, latest series and albums", async () => {
    setup();
    expect(await cardNames("Reprendre")).toEqual(["Les Heures bleues 1 h 12 restantes"]);
    expect(await cardNames("Films ajoutés")).toEqual([
      "Cargo 2020",
      "Sous la neige 2020",
      "Les Heures bleues 2020",
    ]);
    expect(await cardNames("Séries ajoutées")).toEqual(["Brigade du port 2023 · 1 saison"]);
    expect(await cardNames("Albums")).toEqual(["Rivages Artistes divers"]);
  });

  it("leaves out an empty shelf", async () => {
    setup({}, { movies: movies.map((m) => ({ ...m, resume: null })) });
    await shelf("Films ajoutés");
    expect(screen.queryByRole("list", { name: "Reprendre" })).toBeNull();
    expect(screen.queryByRole("list", { name: "Séries ajoutées" })).toBeNull();
  });

  it("opens a series or an album in its own tab, and browses the films", async () => {
    const onOpenSeries = vi.fn();
    const onOpenAlbum = vi.fn();
    const onBrowse = vi.fn();
    const { user } = setup({ onOpenSeries, onOpenAlbum, onBrowse });

    await user.click(within(await shelf("Séries ajoutées")).getByRole("button"));
    expect(onOpenSeries).toHaveBeenCalledWith("s1");
    await user.click(within(await shelf("Albums")).getByRole("button"));
    expect(onOpenAlbum).toHaveBeenCalledWith("a1");
    await user.click(screen.getByRole("button", { name: "Tous les films" }));
    expect(onBrowse).toHaveBeenCalledWith("movies");
  });

  it("walks from the billboard down the shelves with the arrows", async () => {
    const { user } = setup();
    const play = await screen.findByRole("button", { name: "Reprendre" });
    play.focus();
    await user.keyboard("{ArrowRight}");
    expect(screen.getByRole("button", { name: "Tous les films" })).toHaveFocus();
    await user.keyboard("{ArrowDown}");
    expect(
      within(await shelf("Reprendre")).getByRole("button", { name: /^Les Heures bleues/ }),
    ).toHaveFocus();
    await user.keyboard("{ArrowDown}{ArrowRight}");
    expect(
      within(await shelf("Films ajoutés")).getByRole("button", { name: "Sous la neige 2020" }),
    ).toHaveFocus();
  });

  it("points an empty library to the sources", async () => {
    const onBrowse = vi.fn();
    const { user } = setup({ onBrowse }, {});
    expect(
      await screen.findByRole("heading", { name: "Votre médiathèque est vide" }),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Ajouter une source" }));
    expect(onBrowse).toHaveBeenCalledWith("sources");
  });

  it("offers a retry when the library cannot be read", async () => {
    const failure = { code: "storage", message: "Base de données indisponible" } as const;
    const { client, user } = setup({}, { movies }, (c) => c._failMovies(failure));
    expect(await screen.findByText("Base de données indisponible")).toHaveAttribute(
      "role",
      "alert",
    );

    client._failMovies(null);
    await user.click(screen.getByRole("button", { name: "Réessayer" }));
    expect(await screen.findByRole("region", { name: "Les Heures bleues" })).toBeInTheDocument();
  });

  it("has no axe violations", async () => {
    const { container } = setup();
    await shelf("Albums");
    expect(await axeViolations(container)).toEqual([]);
  });
});
