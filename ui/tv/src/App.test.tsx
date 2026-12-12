import { act, render, screen, waitFor } from "@testing-library/react";
import { createFakeApiClient } from "@om/shared";
import { describe, expect, it } from "vitest";
import App from "./App";
import { axeViolations } from "./test/axe";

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

    act(() => client._emitUiEvent({ type: "playback", active: true }));

    expect(screen.queryByRole("tab", { name: "Sources" })).not.toBeInTheDocument();
    const main = screen.getByRole("main", { name: "Lecture en cours" });
    expect(document.documentElement.dataset.playback).toBe("active");
    expect(await axeViolations(main)).toEqual([]);

    act(() => client._emitUiEvent({ type: "playback", active: false }));

    expect(screen.getByRole("tab", { name: "Sources" })).toBeVisible();
    expect(screen.queryByRole("main", { name: "Lecture en cours" })).not.toBeInTheDocument();
    expect(document.documentElement.dataset.playback).toBeUndefined();
  });

  it("takes focus away from the hidden screens and gives it back afterwards", async () => {
    const client = setup();
    const tab = await screen.findByRole("tab", { name: "Sources" });
    act(() => tab.focus());
    expect(tab).toHaveFocus();

    act(() => client._emitUiEvent({ type: "playback", active: true }));

    expect(screen.getByRole("main", { name: "Lecture en cours" })).toHaveFocus();
    expect(tab.closest("[inert]")).not.toBeNull();

    act(() => client._emitUiEvent({ type: "playback", active: false }));

    await waitFor(() => expect(tab).toHaveFocus());
    expect(tab.closest("[inert]")).toBeNull();
  });
});
