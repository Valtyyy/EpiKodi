import { describe, expect, it } from "vitest";
import { clock, spokenTime } from "./time";

describe("clock", () => {
  it("shows minutes and seconds, and hours from one hour", () => {
    expect(clock(0)).toBe("0:00");
    expect(clock(754_000)).toBe("12:34");
    expect(clock(5_524_000)).toBe("1:32:04");
  });
});

describe("spokenTime", () => {
  it("says what a person would", () => {
    expect(spokenTime(4_000)).toBe("4 s");
    expect(spokenTime(724_000)).toBe("12 min 4 s");
    expect(spokenTime(720_000)).toBe("12 min");
    expect(spokenTime(5_524_000)).toBe("1 h 32");
    expect(spokenTime(3_600_000)).toBe("1 h");
  });
});
