import { describe, expect, it } from "vitest";
import type { SettingsSnapshot, UiEvent } from "../index";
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
