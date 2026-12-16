import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  TvApiProvider,
  createFakeApiClient,
  type EpisodeView,
  type FakeSeries,
  type SettingsSnapshot,
} from "@om/shared";
import { describe, expect, it, vi } from "vitest";
import { AnnouncerProvider } from "../components";
import { axeViolations } from "../test/axe";
import { SeriesScreen } from "./SeriesScreen";

const empty: SettingsSnapshot = { entries: [], secrets: [], warnings: [] };

const episode = (id: string, number: number, extra: Partial<EpisodeView> = {}): EpisodeView => ({
  id,
  number,
  title: `Titre ${id}`,
  overview: null,
  still: null,
  duration_ms: 2_400_000,
  watched: false,
  needs_review: false,
  resume: null,
  ...extra,
});

// Lost: season 1 watched up to e1, e2 half-way (12 of 40 minutes), so e2 is the one to resume.
function library(): FakeSeries[] {
  return [
    {
      id: "lost",
      title: "Lost",
      year: 2004,
      overview: "Un avion s'écrase.",
      poster: "a".repeat(64),
      seasons: [
        {
          id: "lost-1",
          number: 1,
          episodes: [
            episode("l1", 1, { watched: true }),
            episode("l2", 2, { resume: { position_ms: 720_000, duration_ms: 2_400_000 } }),
            episode("l3", 3, { needs_review: true }),
          ],
        },
        {
          id: "lost-2",
          number: 2,
          title: "La suite",
          episodes: [episode("l4", 1), episode("l5", 2)],
        },
        { id: "lost-0", number: 0, episodes: [episode("l0", 1)] },
      ],
    },
    {
      id: "dark",
      title: "Dark",
      year: null,
      seasons: [
        {
          id: "dark-1",
          number: 1,
          episodes: [episode("d1", 1, { watched: true }), episode("d2", 2, { watched: true })],
        },
      ],
    },
  ];
}

function setup(shows: FakeSeries[] = library(), onPlay?: (id: string) => void) {
  const client = createFakeApiClient(empty, [], [], [], shows);
  const user = userEvent.setup();
  const utils = render(
    <TvApiProvider client={client}>
      <AnnouncerProvider>
        <SeriesScreen onPlay={onPlay} />
      </AnnouncerProvider>
    </TvApiProvider>,
  );
  return { client, user, ...utils };
}

const announcements = () => screen.getByRole("status", { name: "Annonces" });
const grid = () => screen.findByRole("list", { name: "Séries" });
const episodeList = () => screen.findByRole("list", { name: /^Épisodes, / });

async function open(user: ReturnType<typeof userEvent.setup>, name: RegExp) {
  await grid();
  await user.click(screen.getByRole("button", { name }));
  await episodeList();
}

describe("SeriesScreen grid", () => {
  it("lists the series with their seasons, what is left to watch and the review flag", async () => {
    setup();
    await grid();
    expect(screen.getByRole("heading", { name: "Séries", level: 1 })).toBeInTheDocument();
    const cards = within(screen.getByRole("list", { name: "Séries" })).getAllByRole("button");
    // By title: « Dark » first. Lost has 6 episodes, 5 unwatched, one flagged.
    expect(cards.map((c) => c.textContent)).toEqual([
      "Dark 1 saison",
      "Lost 2004 · 3 saisons · 5 à voir À vérifier",
    ]);
    expect(cards[1].querySelector("img")?.getAttribute("src")).toBe(
      `artwork://localhost/${"a".repeat(64)}`,
    );
    expect(screen.getByText("2 séries")).toBeInTheDocument();
  });

  it("shows an empty state, and has no accessibility violations", async () => {
    const { container } = setup([]);
    expect(await screen.findByText(/Aucune série pour le moment/)).toBeInTheDocument();
    expect(await axeViolations(container)).toEqual([]);
  });

  it("cycles the sort and announces it with the count", async () => {
    const { user, client } = setup();
    await grid();
    await user.click(screen.getByRole("button", { name: /^Tri :/ }));
    await waitFor(() =>
      expect(announcements()).toHaveTextContent(
        "Tri : date d'ajout, des plus récents aux plus anciens, 2 séries",
      ),
    );
    expect(client._seriesRequests().slice(-1)[0]).toMatchObject({ sort: "added", order: "desc" });
  });
});

describe("SeriesScreen series", () => {
  it("shows the series, its seasons and the episodes of the season to resume", async () => {
    const { user, container } = setup();
    await open(user, /^Lost/);
    expect(screen.getByRole("heading", { name: "Lost", level: 1 })).toBeInTheDocument();
    expect(screen.getByText("Un avion s'écrase.")).toBeInTheDocument();

    const seasons = within(screen.getByRole("group", { name: "Saisons" })).getAllByRole("button");
    // By number, the specials last; a season's own title wins over « Saison N ».
    expect(seasons.map((s) => s.textContent)).toEqual([
      "Saison 1",
      "La suite",
      "Épisodes spéciaux",
    ]);
    expect(seasons.map((s) => s.getAttribute("aria-pressed"))).toEqual(["true", "false", "false"]);

    const names = within(screen.getByRole("list", { name: "Épisodes, Saison 1" }))
      .getAllByRole("button")
      .map((b) => b.getAttribute("aria-label"));
    expect(names).toEqual([
      "Épisode 1, Titre l1, vu",
      "Épisode 2, Titre l2, reprise à 12 min",
      "Épisode 3, Titre l3, à vérifier",
    ]);
    expect(await axeViolations(container)).toEqual([]);
  });

  it("draws the resume progress of a started episode only", async () => {
    const { user } = setup();
    await open(user, /^Lost/);
    const rows = within(screen.getByRole("list", { name: /^Épisodes/ })).getAllByRole("listitem");
    const bar = (row: HTMLElement) => within(row).queryByTestId("episode-progress");
    expect(bar(rows[0])).toBeNull();
    expect(bar(rows[1])).toHaveStyle({ width: "30%" });
    expect(bar(rows[2])).toBeNull();
    // The check mark is an icon now: only the word is text.
    expect(within(rows[0]).getByText("Vu")).toBeInTheDocument();
    expect(within(rows[1]).getByText("Reprise à 12 min")).toBeInTheDocument();
  });

  it("puts focus on the episode to resume", async () => {
    const { user } = setup();
    await open(user, /^Lost/);
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^Épisode 2, Titre l2/ })).toHaveFocus(),
    );
  });

  it("falls back to the first episode when everything is watched", async () => {
    const { user } = setup();
    await open(user, /^Dark/);
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^Épisode 1, Titre d1/ })).toHaveFocus(),
    );
  });

  it("switches season with the arrows and OK, and announces it", async () => {
    const { user } = setup();
    await open(user, /^Lost/);
    await waitFor(() => expect(screen.getByRole("button", { name: /^Épisode 2/ })).toHaveFocus());
    await user.keyboard("{ArrowUp}{ArrowUp}");
    // The column is clamped from the episode row to the first control: « Retour ».
    expect(screen.getByRole("button", { name: "Retour aux séries" })).toHaveFocus();
    await user.keyboard("{ArrowRight}{ArrowRight}");
    expect(screen.getByRole("button", { name: "La suite" })).toHaveFocus();
    await user.keyboard("{Enter}");

    const list = await screen.findByRole("list", { name: "Épisodes, La suite" });
    expect(
      within(list)
        .getAllByRole("button")
        .map((b) => b.getAttribute("aria-label")),
    ).toEqual(["Épisode 1, Titre l4", "Épisode 2, Titre l5"]);
    expect(announcements()).toHaveTextContent("La suite, 2 épisodes");
    expect(screen.getByRole("button", { name: "La suite" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    // Focus stays on the season button, ready for the next one.
    expect(screen.getByRole("button", { name: "La suite" })).toHaveFocus();
    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("button", { name: /^Épisode 1, Titre l4/ })).toHaveFocus();
  });

  it("plays the focused episode with OK", async () => {
    const onPlay = vi.fn();
    const { user } = setup(library(), onPlay);
    await open(user, /^Lost/);
    await waitFor(() => expect(screen.getByRole("button", { name: /^Épisode 2/ })).toHaveFocus());
    await user.keyboard("{Enter}");
    expect(onPlay).toHaveBeenCalledWith("l2");
  });

  it("does nothing on OK when no player is wired yet", async () => {
    const { user } = setup();
    await open(user, /^Lost/);
    await user.click(screen.getByRole("button", { name: /^Épisode 3/ }));
    expect(screen.getByRole("heading", { name: "Lost", level: 1 })).toBeInTheDocument();
  });

  it("goes back to the grid on Escape, with focus on the series it came from", async () => {
    const { user } = setup();
    await open(user, /^Lost/);
    await user.keyboard("{Escape}");
    await grid();
    await waitFor(() => expect(screen.getByRole("button", { name: /^Lost/ })).toHaveFocus());
    // Lost is the second card: the position is restored, not just the first card.
    await user.keyboard("{ArrowLeft}");
    expect(screen.getByRole("button", { name: /^Dark/ })).toHaveFocus();
  });

  it("keeps the sort when coming back from a series", async () => {
    const { user } = setup();
    await grid();
    await user.click(screen.getByRole("button", { name: /^Tri :/ }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /^Tri : Ajout/ })).toBeInTheDocument(),
    );
    await open(user, /^Dark/);
    await user.keyboard("{Escape}");
    await grid();
    expect(screen.getByRole("button", { name: /^Tri : Ajout/ })).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: /^Dark/ })).toHaveFocus());
  });

  it("goes back with the button too", async () => {
    const { user } = setup();
    await open(user, /^Dark/);
    await user.click(screen.getByRole("button", { name: "Retour aux séries" }));
    await grid();
    await waitFor(() => expect(screen.getByRole("button", { name: /^Dark/ })).toHaveFocus());
  });

  it("reports a series that cannot be loaded, and still goes back", async () => {
    const { user, client } = setup();
    await grid();
    client._failSeries({ code: "storage", message: "Base illisible." });
    await user.click(screen.getByRole("button", { name: /^Lost/ }));
    expect(await screen.findByText("Base illisible.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Retour aux séries" })).toHaveFocus();
    await user.keyboard("{Escape}");
    expect(await grid()).toBeInTheDocument();
  });

  it("reports the episodes of a season that cannot be loaded, with a retry", async () => {
    const { user, client } = setup();
    await grid();
    client._failEpisodes({ code: "storage", message: "Saison illisible." });
    await user.click(screen.getByRole("button", { name: /^Lost/ }));
    expect(await screen.findByText("Saison illisible.")).toBeInTheDocument();
    client._failEpisodes(null);
    await user.click(screen.getByRole("button", { name: "Réessayer" }));
    expect(await episodeList()).toBeInTheDocument();
  });
});
