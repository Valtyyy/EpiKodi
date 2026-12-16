import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  TvApiProvider,
  createFakeApiClient,
  sampleMovies,
  type MovieView,
  type SettingsSnapshot,
} from "@om/shared";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MOVIES_PAGE_SIZE } from "../api/movies";
import { AnnouncerProvider } from "../components";
import { axeViolations } from "../test/axe";
import { MoviesScreen } from "./MoviesScreen";

const empty: SettingsSnapshot = { entries: [], secrets: [], warnings: [] };

const movie = (
  id: string,
  title: string,
  year: number | null,
  extra: Partial<MovieView> = {},
): MovieView => ({
  id,
  title,
  year,
  poster: null,
  backdrop: null,
  overview: null,
  needs_review: false,
  watched: false,
  favorite: false,
  resume: null,
  ...extra,
});

// In the order they entered the library.
const library = [
  movie("m1", "Matrix", 1999),
  movie("m2", "Alien", 1979, { poster: "a".repeat(64) }),
  movie("m3", "Zodiac", 2007, { needs_review: true }),
  movie("m4", "Blade Runner", 1982),
];

function setup(
  movies: MovieView[] = library,
  onSelect?: (m: MovieView) => void,
  prepare?: (client: ReturnType<typeof createFakeApiClient>) => void,
) {
  const client = createFakeApiClient(empty, [], [], movies);
  prepare?.(client);
  const user = userEvent.setup();
  const utils = render(
    <TvApiProvider client={client}>
      <AnnouncerProvider>
        <MoviesScreen onSelect={onSelect} />
      </AnnouncerProvider>
    </TvApiProvider>,
  );
  return { client, user, ...utils };
}

const grid = () => screen.findByRole("list", { name: "Films" });
const cards = () => within(screen.getByRole("list", { name: "Films" })).getAllByRole("button");
const titles = () => cards().map((c) => c.textContent);
const announcements = () => screen.getByRole("status", { name: "Annonces" });

afterEach(() => vi.restoreAllMocks());

describe("MoviesScreen", () => {
  it("shows a poster grid: title, year, poster when there is one, and the review flag", async () => {
    setup();
    await grid();
    expect(titles()).toEqual([
      "Alien 1979",
      "Blade Runner 1982",
      "Matrix 1999",
      "Zodiac 2007 À vérifier",
    ]);
    // The poster is read through the artwork scheme; the others get a placeholder.
    const alien = cards()[0];
    expect(alien.querySelector("img")).toHaveAttribute(
      "src",
      `artwork://localhost/${"a".repeat(64)}`,
    );
    expect(cards()[1].querySelector("img")).toBeNull();
    // The flag is part of the accessible name, not only a colour.
    expect(screen.getByRole("button", { name: "Zodiac 2007 À vérifier" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Films", level: 1 })).toBeInTheDocument();
    expect(screen.getByText("4 films")).toBeInTheDocument();
  });

  it("keeps a card without a year readable", async () => {
    setup([movie("x", "Sans date", null)]);
    await grid();
    expect(screen.getByRole("button", { name: "Sans date" })).toBeInTheDocument();
    expect(screen.getByText("1 film")).toBeInTheDocument();
  });

  it("is walked with the arrows: controls, then rows of five cards", async () => {
    const { user } = setup(sampleMovies(12));
    await grid();
    await user.tab();
    expect(screen.getByRole("button", { name: /^Tri :/ })).toHaveFocus();
    await user.keyboard("{ArrowRight}");
    expect(screen.getByRole("button", { name: /^Afficher :/ })).toHaveFocus();
    await user.keyboard("{ArrowDown}");
    expect(cards()[1]).toHaveFocus();
    await user.keyboard("{ArrowRight}{ArrowRight}");
    expect(cards()[3]).toHaveFocus();
    await user.keyboard("{ArrowDown}");
    expect(cards()[8]).toHaveFocus();
    await user.keyboard("{ArrowDown}");
    // The last row has two cards: the column is clamped.
    expect(cards()[11]).toHaveFocus();
    // The clamped column is kept on the way back up.
    await user.keyboard("{ArrowUp}{ArrowUp}");
    expect(cards()[1]).toHaveFocus();
    await user.keyboard("{ArrowUp}");
    expect(screen.getByRole("button", { name: /^Afficher :/ })).toHaveFocus();
  });

  it("cycles the sort, announces it with the count, and asks the backend for it", async () => {
    const { client, user } = setup();
    await grid();
    const sort = screen.getByRole("button", { name: "Tri : Titre (A à Z)" });

    await user.click(sort);
    expect(sort).toHaveTextContent("Tri : Année (récents d'abord)");
    await waitFor(() =>
      expect(titles().map((t) => t?.split(" ")[0])).toEqual(["Zodiac", "Matrix", "Blade", "Alien"]),
    );
    await waitFor(() =>
      expect(announcements()).toHaveTextContent(
        "Tri : année, des plus récents aux plus anciens, 4 films",
      ),
    );

    await user.click(sort);
    expect(sort).toHaveTextContent("Tri : Ajout (récents d'abord)");
    await waitFor(() =>
      expect(titles().map((t) => t?.split(" ")[0])).toEqual(["Blade", "Zodiac", "Alien", "Matrix"]),
    );

    await user.click(sort);
    expect(sort).toHaveTextContent("Tri : Titre (A à Z)");
    // Back to a listing already in the cache: still announced.
    await waitFor(() =>
      expect(announcements()).toHaveTextContent("Tri : titre, de A à Z, 4 films"),
    );
    expect(client._movieRequests().map((q) => [q.sort, q.order])).toEqual([
      ["title", "asc"],
      ["year", "desc"],
      ["added", "desc"],
      ["title", "asc"],
    ]);
    // Focus stays on the control that was pressed.
    expect(sort).toHaveFocus();
  });

  it("filters the works to check, and says so when there are none", async () => {
    const { client, user } = setup();
    await grid();
    const filter = screen.getByRole("button", { name: "Afficher : Tous" });

    await user.click(filter);
    expect(filter).toHaveTextContent("Afficher : À vérifier");
    await waitFor(() => expect(titles()).toEqual(["Zodiac 2007 À vérifier"]));
    await waitFor(() =>
      expect(announcements()).toHaveTextContent("Affichage : À vérifier, 1 film à vérifier"),
    );
    expect(client._movieRequests().slice(-1)[0]).toMatchObject({ filter: "needs_review" });

    await user.click(filter);
    await waitFor(() => expect(cards()).toHaveLength(4));
  });

  it("explains an empty review list without hiding the controls", async () => {
    const { user } = setup([movie("m1", "Alien", 1979)]);
    await grid();
    await user.click(screen.getByRole("button", { name: "Afficher : Tous" }));
    expect(await screen.findByText("Aucun film à vérifier.")).toBeInTheDocument();
    expect(screen.queryByRole("list", { name: "Films" })).toBeNull();
    expect(screen.getByRole("button", { name: "Afficher : À vérifier" })).toBeInTheDocument();
  });

  it("points to the Sources screen when the library has no movie", async () => {
    setup([]);
    expect(await screen.findByText(/Aucun film pour le moment/)).toHaveTextContent(
      "Ajoutez une source dans l'onglet Sources",
    );
    expect(screen.queryByRole("list", { name: "Films" })).toBeNull();
  });

  it("shows a loading state, then a failure in the shared error format, then retries", async () => {
    const { client, user } = setup(library, undefined, (c) =>
      c._failMovies({
        code: "storage",
        message: "Base de données indisponible.",
        suggestion: "Redémarrez l'application.",
      }),
    );
    expect(screen.getByText("Chargement…")).toBeInTheDocument();
    expect(await screen.findByText(/Base de données indisponible/)).toHaveTextContent(
      "Base de données indisponible. Redémarrez l'application.",
    );
    expect(screen.queryByRole("list", { name: "Films" })).toBeNull();

    client._failMovies(null);
    await user.click(screen.getByRole("button", { name: "Réessayer" }));
    await grid();
    expect(screen.queryByText(/Base de données indisponible/)).toBeNull();
  });

  it("loads the next page when focus nears the end, and stops at the last one", async () => {
    const { client, user } = setup(sampleMovies(130));
    await grid();
    expect(cards()).toHaveLength(MOVIES_PAGE_SIZE);
    expect(screen.getByText("130 films")).toBeInTheDocument();
    expect(client._movieRequests()).toHaveLength(1);

    // Far from the end: nothing to load yet.
    act(() => cards()[MOVIES_PAGE_SIZE - 11].focus());
    expect(client._movieRequests()).toHaveLength(1);

    act(() => cards()[MOVIES_PAGE_SIZE - 10].focus());
    await waitFor(() => expect(cards()).toHaveLength(2 * MOVIES_PAGE_SIZE));
    expect(client._movieRequests().map((q) => [q.offset, q.limit])).toEqual([
      [0, MOVIES_PAGE_SIZE],
      [MOVIES_PAGE_SIZE, MOVIES_PAGE_SIZE],
    ]);

    // Down the last rows with the arrows, as a viewer would.
    act(() => cards()[2 * MOVIES_PAGE_SIZE - 6].focus());
    await user.keyboard("{ArrowDown}");
    await waitFor(() => expect(cards()).toHaveLength(130));
    expect(client._movieRequests()).toHaveLength(3);
    expect(titles().slice(-1)[0]).toMatch(/^Film 0130/);

    act(() => cards()[129].focus());
    expect(client._movieRequests()).toHaveLength(3);
  });

  it("keeps the grid and reports a failed next page", async () => {
    const { client } = setup(sampleMovies(100));
    await grid();
    client._failMovies({ code: "storage", message: "Base de données indisponible." });
    act(() => cards()[MOVIES_PAGE_SIZE - 1].focus());
    expect(await screen.findByText(/La suite n'a pas pu être chargée/)).toHaveTextContent(
      "La suite n'a pas pu être chargée : Base de données indisponible.",
    );
    expect(cards()).toHaveLength(MOVIES_PAGE_SIZE);

    // The next move of focus tries again.
    client._failMovies(null);
    act(() => cards()[MOVIES_PAGE_SIZE - 2].focus());
    await waitFor(() => expect(cards()).toHaveLength(100));
  });

  it("hands the chosen movie to the screen that will open it", async () => {
    const onSelect = vi.fn();
    const { user } = setup(library, onSelect);
    await grid();
    await user.click(screen.getByRole("button", { name: "Matrix 1999" }));
    expect(onSelect).toHaveBeenCalledWith(expect.objectContaining({ id: "m1", title: "Matrix" }));
    // OK on the remote is Enter on the focused card.
    cards()[1].focus();
    await user.keyboard("{Enter}");
    expect(onSelect).toHaveBeenLastCalledWith(expect.objectContaining({ id: "m4" }));
  });

  it("does nothing when no screen takes the selection yet", async () => {
    const { user } = setup();
    await grid();
    await user.click(cards()[0]);
    expect(screen.getByRole("heading", { name: "Films", level: 1 })).toBeInTheDocument();
  });

  it("makes no network request while browsing (C6)", async () => {
    const fetch = vi.spyOn(globalThis, "fetch");
    const { user } = setup(sampleMovies(70));
    await grid();
    await user.click(screen.getByRole("button", { name: /^Tri :/ }));
    act(() => cards()[MOVIES_PAGE_SIZE - 1].focus());
    await waitFor(() => expect(cards()).toHaveLength(70));
    expect(fetch).not.toHaveBeenCalled();
  });

  it("has no axe violations with a grid", async () => {
    const { container } = setup(sampleMovies(12));
    await grid();
    expect(await axeViolations(container)).toEqual([]);
  });

  it("has no axe violations when empty", async () => {
    const { container } = setup([]);
    await screen.findByText(/Aucun film pour le moment/);
    expect(await axeViolations(container)).toEqual([]);
  });

  it("has no axe violations when the load failed", async () => {
    const { container } = setup([], undefined, (c) =>
      c._failMovies({ code: "storage", message: "Base de données indisponible." }),
    );
    await screen.findByText(/Base de données indisponible/);
    expect(await axeViolations(container)).toEqual([]);
  });
});
