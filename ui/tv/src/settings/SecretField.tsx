import { useId, useState } from "react";
import { useTvApi, type AppError, type GridItemProps, type SecretStatus } from "@om/shared";
import { useStoreSecretStatus } from "../api/settings";
import { Button, useAnnounce } from "../components";
import { formatError } from "../format";
import { KeyboardDialog } from "./KeyboardDialog";
import { secretLabel, secretStateText } from "./labels";

export interface SecretFieldProps {
  status: SecretStatus;
  /** Roving-grid props for the two action buttons (Remplacer/Saisir, Effacer). */
  getGridProps?: (col: number) => GridItemProps;
}

/**
 * Write-only secret editor (C7): shows state text only. The typed value lives in the
 * keyboard dialog's state, is dropped on submit and is never rendered back.
 */
export function SecretField({ status, getGridProps }: SecretFieldProps) {
  const api = useTvApi();
  const storeStatus = useStoreSecretStatus();
  const id = useId();
  const [editing, setEditing] = useState(false);
  const [error, setError] = useState<string>();
  const announce = useAnnounce();
  const label = secretLabel(status.key);
  const writable = status.state === "ok";

  // Announcements never contain the value, only the outcome.
  async function run(action: () => Promise<SecretStatus>, done: (s: SecretStatus) => string) {
    try {
      const next = await action();
      setError(undefined);
      storeStatus(next);
      announce(done(next));
    } catch (err) {
      const msg = formatError(err as AppError);
      setError(msg);
      announce(msg);
    }
  }

  const describedBy = `${id}-state${error ? ` ${id}-error` : ""}`;
  return (
    <div className="flex flex-col gap-2 py-4">
      <span id={`${id}-label`} className="text-tv-md">
        {label}
      </span>
      <p id={`${id}-state`} className="text-tv-md">
        {secretStateText(status)}
      </p>
      <div className="flex gap-3">
        <Button
          aria-label={`${status.configured ? "Remplacer" : "Saisir"} ${label}`}
          aria-describedby={describedBy}
          aria-haspopup="dialog"
          disabled={!writable}
          onClick={() => setEditing(true)}
          {...getGridProps?.(0)}
        >
          {status.configured ? "Remplacer" : "Saisir"}
        </Button>
        <Button
          aria-label={`Effacer ${label}`}
          aria-describedby={describedBy}
          disabled={!writable || !status.configured}
          onClick={() =>
            void run(
              () => api.clearSecret(status.key),
              () => `${label} effacée`,
            )
          }
          {...getGridProps?.(1)}
        >
          Effacer
        </Button>
      </div>
      {error && (
        <p id={`${id}-error`} className="text-tv-sm text-danger">
          {error}
        </p>
      )}
      {editing && (
        <KeyboardDialog
          label={label}
          secret
          onCancel={() => setEditing(false)}
          onSubmit={(value) => {
            setEditing(false);
            void run(
              () => api.setSecret(status.key, value),
              () => `${label} enregistrée`,
            );
          }}
        />
      )}
    </div>
  );
}
