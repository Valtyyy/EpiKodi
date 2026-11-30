import { afterEach, describe, expect, it, vi } from "vitest";
import { createHttpApiClient } from "./http";

function stubFetch(impl: () => Promise<Response>) {
  const fetch = vi.fn(impl);
  vi.stubGlobal("fetch", fetch);
  return fetch;
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("HttpApiClient", () => {
  it("posts the action to the control API", async () => {
    const fetch = stubFetch(async () => new Response(null, { status: 204 }));
    await createHttpApiClient().sendInput("left");
    expect(fetch).toHaveBeenCalledWith("/api/v1/input", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ action: "left" }),
    });
  });

  it("passes the server's AppError through", async () => {
    const error = { code: "unauthorized", message: "Appareil non associé" };
    stubFetch(async () => Response.json(error, { status: 401 }));
    await expect(createHttpApiClient().sendInput("ok")).rejects.toEqual(error);
  });

  it("turns a response without an AppError body into one", async () => {
    stubFetch(async () => new Response("Bad Gateway", { status: 502 }));
    await expect(createHttpApiClient().sendInput("ok")).rejects.toMatchObject({
      code: "http",
      message: "Erreur 502 de la télé",
    });
  });

  it("reports a network failure as unreachable", async () => {
    stubFetch(async () => {
      throw new TypeError("Failed to fetch");
    });
    await expect(createHttpApiClient().sendInput("back")).rejects.toMatchObject({
      code: "unreachable",
    });
  });
});
