import { describe, expect, it } from "vitest";
import type { MovieQuery, SettingsSnapshot, UiEvent } from "../index";
import { createFakeApiClient } from "./fake";

const empty: SettingsSnapshot = { entries: [], secrets: [], warnings: [] };

describe("fake source health", () => {
  it("serves the initial states, then follows source_health events", async () => {
    const client = createFakeApiClient(empty, [{ source_id: "films", health: "online" }]);
    const seen: UiEvent[] = [];
    client.onUiEvent((e) => seen.push(e));

    client._emitUiEvent({ type: "source_health", source_id: "films", health: "unreachable" });
    client._emitUiEvent({ type: "source_health", source_id: "nas", health: "slow" });

    expect(await client.getSourceHealth()).toEqual([
      { source_id: "films", health: "unreachable" },
      { source_id: "nas", health: "slow" },
    ]);
    expect(seen).toHaveLength(2);
  });
});

describe("fake movie listing", () => {
  const movie = (id: string, title: string, year: number | null, review = false) => ({
    id,
    title,
    year,
    poster: null,
    needs_review: review,
    watched: false,
    favorite: false,
  });
  const library = [
    movie("m1", "Matrix", 1999),
    movie("m2", "Alien", 1979),
    movie("m3", "Zodiac", null, true),
    movie("m4", "Alien", 1986),
  ];
  const ask = (query: Partial<MovieQuery>) =>
    createFakeApiClient(empty, [], [], library)
      .listMovies({ sort: "title", order: "asc", filter: "all", limit: 10, offset: 0, ...query })
      .then((page) => page.items.map((m) => m.id));

  it("sorts like the repository: ties by id, unknown years last in both directions", async () => {
    expect(await ask({})).toEqual(["m2", "m4", "m1", "m3"]);
    expect(await ask({ sort: "year", order: "asc" })).toEqual(["m2", "m4", "m1", "m3"]);
    expect(await ask({ sort: "year", order: "desc" })).toEqual(["m1", "m4", "m2", "m3"]);
    expect(await ask({ sort: "added", order: "desc" })).toEqual(["m4", "m3", "m2", "m1"]);
  });

  it("filters, pages, and counts the whole listing", async () => {
    expect(await ask({ filter: "needs_review" })).toEqual(["m3"]);
    const page = await createFakeApiClient(empty, [], [], library).listMovies({
      sort: "title",
      order: "asc",
      filter: "all",
      limit: 2,
      offset: 2,
    });
    expect(page.items.map((m) => m.id)).toEqual(["m1", "m3"]);
    expect([page.total, page.offset]).toEqual([4, 2]);
  });

  it("can be made to fail with an AppError", async () => {
    const client = createFakeApiClient(empty);
    client._failMovies({ code: "storage", message: "Base de données indisponible" });
    await expect(
      client.listMovies({ sort: "title", order: "asc", filter: "all", limit: 1, offset: 0 }),
    ).rejects.toMatchObject({ code: "storage" });
  });
});

describe("fake series browsing", () => {
  const episode = (id: string, number: number, watched = false) => ({
    id,
    number,
    title: `Épisode ${number}`,
    overview: null,
    still: null,
    duration_ms: 60_000,
    watched,
    needs_review: false,
    resume: null,
  });
  const shows = [
    {
      id: "s1",
      title: "Lost",
      year: 2004,
      seasons: [
        { id: "s1-sp", number: 0, episodes: [episode("e0", 1)] },
        { id: "s1-2", number: 2, episodes: [episode("e3", 1)] },
        { id: "s1-1", number: 1, episodes: [episode("e2", 2), episode("e1", 1, true)] },
      ],
    },
    { id: "s2", title: "Another Show", year: null, seasons: [] },
    {
      id: "s3",
      title: "The Wire",
      year: 2002,
      seasons: [{ id: "s3-1", number: 1, episodes: [episode("w1", 1)] }],
    },
  ];

  it("lists series that have episodes, by title or by date added", async () => {
    const client = createFakeApiClient(empty, [], [], [], shows);
    const byTitle = await client.listSeries({ sort: "title", order: "asc", limit: 10, offset: 0 });
    expect(byTitle.items.map((s) => s.id)).toEqual(["s1", "s3"]);
    expect(byTitle.items[0]).toMatchObject({
      season_count: 3,
      episode_count: 4,
      unwatched_count: 3,
    });
    const added = await client.listSeries({ sort: "added", order: "desc", limit: 1, offset: 0 });
    expect(added.items.map((s) => s.id)).toEqual(["s3"]);
    expect(added.total).toBe(2);
  });

  it("orders seasons with the specials last and points at the episode to resume", async () => {
    const client = createFakeApiClient(empty, [], [], [], shows);
    const detail = await client.seriesDetail("s1");
    expect(detail.seasons.map((s) => s.number)).toEqual([1, 2, 0]);
    expect(detail.next_episode).toEqual({ season_id: "s1-1", media_item_id: "e2" });
    const episodes = await client.listEpisodes("s1-1");
    expect(episodes.map((e) => e.id)).toEqual(["e1", "e2"]);
    await expect(client.seriesDetail("nope")).rejects.toMatchObject({ code: "not_found" });
    await expect(client.listEpisodes("nope")).rejects.toMatchObject({ code: "not_found" });
  });

  it("resumes an episode left off before an earlier one never started", async () => {
    const leftOff = { ...episode("e3", 1), resume: { position_ms: 30_000, duration_ms: 60_000 } };
    const client = createFakeApiClient(
      empty,
      [],
      [],
      [],
      [
        {
          ...shows[0],
          seasons: [
            shows[0].seasons[0],
            { ...shows[0].seasons[1], episodes: [leftOff] },
            shows[0].seasons[2],
          ],
        },
      ],
    );
    const detail = await client.seriesDetail("s1");
    expect(detail.next_episode).toEqual({ season_id: "s1-2", media_item_id: "e3" });
  });
});
