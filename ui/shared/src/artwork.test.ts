import { describe, expect, it } from "vitest";
import { artworkUrl } from "./artwork";

describe("artworkUrl", () => {
  it("points the webview at the artwork scheme", () => {
    const id = "ab".repeat(32);
    expect(artworkUrl(id)).toBe(`artwork://localhost/${id}`);
  });

  it("never lets an id change the path", () => {
    expect(artworkUrl("../x?y#z")).toBe("artwork://localhost/..%2Fx%3Fy%23z");
  });
});
