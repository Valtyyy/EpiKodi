import type { ApiClient, AppError } from "@om/shared";

/** Same origin as the page: the axum control API serves both (ARCHITECTURE.md section 8). */
const BASE = "/api/v1";

function isAppError(value: unknown): value is AppError {
  const v = value as Partial<AppError> | null;
  return typeof v?.code === "string" && typeof v.message === "string";
}

/**
 * POSTs JSON and rejects with an `AppError`, like the Tauri client, so components handle
 * failures the same way on both devices. The session cookie is sent by default (same
 * origin): a browser cannot add an `Authorization` header to the WebSocket anyway.
 */
async function post(path: string, body: unknown): Promise<void> {
  let res: Response;
  try {
    res = await fetch(`${BASE}${path}`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
  } catch {
    // Wi-Fi lost or TV off: fetch rejects with a bare TypeError.
    throw {
      code: "unreachable",
      message: "Télé injoignable",
      suggestion: "Vérifiez que le téléphone est sur le même réseau que la télé",
    } satisfies AppError;
  }
  if (res.ok) return;
  const payload: unknown = await res.json().catch(() => null);
  if (isAppError(payload)) throw payload;
  throw { code: "http", message: `Erreur ${res.status} de la télé` } satisfies AppError;
}

/** The phone's `ApiClient`, over the control API. */
export function createHttpApiClient(): ApiClient {
  return {
    sendInput: (action) => post("/input", { action }),
  };
}
