import { describe, expect, it } from "vitest";
import type { AlbumQuery, MovieQuery, SettingsSnapshot, UiEvent } from "../index";
import { createFakeApiClient, sampleMovies } from "./fake";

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

describe("fake playback", () => {
  it("plays a known work, follows the controls and pushes every change", async () => {
    const client = createFakeApiClient(empty, [], [], sampleMovies(1));
    const seen: UiEvent[] = [];
    client.onUiEvent((e) => seen.push(e));

    await expect(client.play("nope")).rejects.toMatchObject({ code: "not_found" });
    await expect(client.pause()).rejects.toMatchObject({ code: "not_playing" });
    await client.play("movie-1");
    await client.togglePause();
    await client.seek({ mode: "relative", seconds: -10 });
    await client.setVolume(140);

    expect(await client.getPlaybackState()).toMatchObject({
      status: "paused",
      media_item_id: "movie-1",
      title: "Film 0001",
      kind: "movie",
      position_ms: 0,
      volume: 100,
      video_active: true,
    });
    await client.stop();
    expect((await client.getPlaybackState()).status).toBe("idle");
    expect(seen.map((e) => e.type)).toEqual(Array(5).fill("playback"));
    expect(client._playRequests()).toEqual(["nope", "movie-1"]);
  });
});

describe("fake movie listing", () => {
  const movie = (id: string, title: string, year: number | null, review = false) => ({
    id,
    title,
    year,
    poster: null,
    backdrop: null,
    overview: null,
    needs_review: review,
    watched: false,
    favorite: false,
    resume: null,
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

  it("lists started, unfinished movies with the latest one first", async () => {
    const resume = { position_ms: 60_000, duration_ms: 6_000_000 };
    const started = [
      { ...movie("m1", "Matrix", 1999), resume },
      movie("m2", "Alien", 1979),
      { ...movie("m3", "Zodiac", 2007), resume, watched: true },
      { ...movie("m4", "Heat", 1995), resume },
    ];
    const page = await createFakeApiClient(empty, [], [], started).listMovies({
      sort: "last_played",
      order: "desc",
      filter: "in_progress",
      limit: 10,
      offset: 0,
    });
    expect(page.items.map((m) => m.id)).toEqual(["m4", "m1"]);
    expect(page.total).toBe(2);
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

describe("fake music listing", () => {
  const t = (id: string, title: string, number: number | null, disc: number | null = 1) => ({
    id,
    title,
    number,
    disc: number === null ? null : disc,
    duration_ms: null,
    artist_name: null,
  });
  const dp = { id: "dp", name: "Daft Punk" };
  const albums = [
    { id: "b", title: "Homework", year: 1997, artist: dp, tracks: [t("h1", "Da Funk", 1)] },
    {
      id: "a",
      title: "Discovery",
      year: null,
      cover: "c".repeat(64),
      artist: dp,
      tracks: [
        t("z", "Zeta", null),
        t("d2", "Bonus", 1, 2),
        t("d1b", "Aerodynamic", 2),
        t("d1a", "One More Time", 1),
      ],
    },
    { id: "e", title: "Empty", year: 2000, artist: dp, tracks: [] },
    { id: "v", title: "Hits", year: 2005, artist: null, tracks: [t("x", "Hit", 1)] },
  ];
  const client = () => createFakeApiClient(empty, [], [], [], [], albums);

  it("counts what an artist has, takes the cover of the first album with one, skips empties", async () => {
    const page = await client().listArtists({ order: "asc", limit: 10, offset: 0 });
    expect(page.items).toEqual([
      {
        id: "dp",
        name: "Daft Punk",
        album_count: 2,
        track_count: 5,
        cover: "c".repeat(64),
      },
    ]);
  });

  it("filters by artist, puts unknown years last, and pages", async () => {
    const api = client();
    const base: AlbumQuery = { artist_id: null, sort: "year", order: "asc", limit: 10, offset: 0 };
    const ids = async (q: Partial<AlbumQuery>) =>
      (await api.listAlbums({ ...base, ...q })).items.map((a) => a.id);
    expect(await ids({})).toEqual(["b", "v", "a"]);
    expect(await ids({ order: "desc" })).toEqual(["v", "b", "a"]);
    expect(await ids({ artist_id: "dp", sort: "title", order: "asc" })).toEqual(["a", "b"]);
    const second = await api.listAlbums({ ...base, limit: 1, offset: 1 });
    expect([second.total, second.items.map((a) => a.id)]).toEqual([3, ["v"]]);
  });

  it("orders tracks by disc and number, untagged last, and rejects unknown albums", async () => {
    const api = client();
    const detail = await api.albumDetail("a");
    expect(detail.tracks.map((x) => x.id)).toEqual(["d1a", "d1b", "d2", "z"]);
    expect(detail.album.track_count).toBe(4);
    await expect(api.albumDetail("nope")).rejects.toMatchObject({ code: "not_found" });
  });
});
