// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useQuery } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { SettingsSnapshot } from "../index";
import { ApiProvider, TvApiProvider, useApi, useTvApi } from "./context";
import { createFakeApiClient } from "./fake";

const empty: SettingsSnapshot = { entries: [], secrets: [], warnings: [] };

afterEach(cleanup);

/** A device-agnostic component: written against `ApiClient` only. */
function OkButton() {
  const api = useApi();
  return (
    <button type="button" onClick={() => void api.sendInput("ok")}>
      OK
    </button>
  );
}

function SecretCount() {
  const api = useTvApi();
  const { data } = useQuery({ queryKey: ["settings"], queryFn: () => api.getSettings() });
  return <p>{data ? `${data.secrets.length} secrets` : "…"}</p>;
}

describe("ApiProvider", () => {
  it("lets a shared component run on the fake client", async () => {
    const client = createFakeApiClient(empty);
    render(
      <ApiProvider client={client}>
        <OkButton />
      </ApiProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: "OK" }));
    await waitFor(() => expect(client._inputs()).toEqual(["ok"]));
  });

  it("serves shared components under the TV provider too", async () => {
    const client = createFakeApiClient(empty);
    render(
      <TvApiProvider client={client}>
        <OkButton />
        <SecretCount />
      </TvApiProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: "OK" }));
    expect(await screen.findByText("0 secrets")).toBeTruthy();
    expect(client._inputs()).toEqual(["ok"]);
  });

  it("does not retry a rejected query", async () => {
    const client = createFakeApiClient(empty);
    const getSettings = vi
      .spyOn(client, "getSettings")
      .mockRejectedValue({ code: "internal", message: "boom" });
    function Failing() {
      const { error } = useQuery({ queryKey: ["s"], queryFn: () => client.getSettings() });
      return <p>{error ? error.message : "…"}</p>;
    }
    render(
      <ApiProvider client={client}>
        <Failing />
      </ApiProvider>,
    );
    expect(await screen.findByText("boom")).toBeTruthy();
    expect(getSettings).toHaveBeenCalledTimes(1);
  });

  it("refuses TV-only operations outside the TV provider", () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    expect(() =>
      render(
        <ApiProvider client={createFakeApiClient(empty)}>
          <SecretCount />
        </ApiProvider>,
      ),
    ).toThrow("useTvApi must be used inside <TvApiProvider>");
  });
});
