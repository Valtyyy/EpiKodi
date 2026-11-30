import type { AppError } from "./generated/AppError";

export function isAppError(value: unknown): value is AppError {
  const v = value as Partial<AppError> | null;
  return typeof v?.code === "string" && typeof v.message === "string";
}

/**
 * Any rejection as an `AppError`. Clients reject with `AppError`, but not everything
 * goes through them: Tauri rejects with a plain string when a command is unknown or its
 * arguments do not deserialize, and a bug throws an `Error`. Without this, a `catch`
 * that casts would display `undefined`.
 */
export function toAppError(value: unknown): AppError {
  if (isAppError(value)) return value;
  if (value instanceof Error) return { code: "internal", message: value.message };
  if (typeof value === "string" && value !== "") return { code: "internal", message: value };
  return { code: "internal", message: "Erreur inattendue." };
}

/**
 * Message then suggestion as one sentence, for places with a single line of text (an
 * announcement, a screen-level error). Rust messages already end with a period: adding
 * one would show "Valeur hors limites.. Saisissez…".
 */
export function formatError(err: AppError): string {
  if (!err.suggestion) return err.message;
  const sep = /[.!?…]$/.test(err.message) ? " " : ". ";
  return `${err.message}${sep}${err.suggestion}`;
}

/**
 * The form field an error belongs to: its `field` when the form shows that field,
 * otherwise the field the user was acting on. An error naming a field that is not on
 * the form (`storage`, a hidden setting) must not vanish.
 */
export function errorField(err: AppError, shown: ReadonlySet<string>, acting: string): string {
  return err.field !== undefined && shown.has(err.field) ? err.field : acting;
}
