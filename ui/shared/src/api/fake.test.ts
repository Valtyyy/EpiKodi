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
