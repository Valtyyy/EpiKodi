import { describe, expect, it } from "vitest";
import { errorField, formatError, isAppError, toAppError } from "./errors";

describe("toAppError", () => {
  it("keeps an AppError as is", () => {
    const err = { code: "validation", message: "Valeur hors limites.", field: "a" };
    expect(toAppError(err)).toBe(err);
  });

  it("wraps what Tauri rejects with when a command cannot run", () => {
    expect(toAppError("Command get_setings not found")).toEqual({
      code: "internal",
      message: "Command get_setings not found",
    });
  });

  it("wraps an Error and anything else", () => {
    expect(toAppError(new TypeError("boom"))).toEqual({ code: "internal", message: "boom" });
    expect(toAppError(undefined).message).toBe("Erreur inattendue.");
    expect(toAppError({ code: 1 }).message).toBe("Erreur inattendue.");
    expect(isAppError({ code: "x" })).toBe(false);
  });
});

describe("formatError", () => {
  it("is the message alone without a suggestion", () => {
    expect(formatError({ code: "x", message: "Disque plein" })).toBe("Disque plein");
  });

  it("never doubles the period of a Rust message", () => {
    expect(
      formatError({
        code: "validation",
        message: "Valeur hors limites.",
        suggestion: "Saisissez un entier entre 1 et 9.",
      }),
    ).toBe("Valeur hors limites. Saisissez un entier entre 1 et 9.");
  });

  it("adds the period a message lacks", () => {
    expect(formatError({ code: "x", message: "Boom", suggestion: "Réessayez." })).toBe(
      "Boom. Réessayez.",
    );
  });
});

describe("errorField", () => {
  const shown = new Set(["network.timeout_ms", "log.level"]);

  it("binds to the field the error names when the form shows it", () => {
    const err = { code: "validation", message: "x", field: "log.level" };
    expect(errorField(err, shown, "network.timeout_ms")).toBe("log.level");
  });

  it("falls back to the field being edited otherwise", () => {
    const acting = "network.timeout_ms";
    expect(errorField({ code: "storage", message: "x" }, shown, acting)).toBe(acting);
    expect(errorField({ code: "x", message: "x", field: "hidden.key" }, shown, acting)).toBe(
      acting,
    );
  });
});
