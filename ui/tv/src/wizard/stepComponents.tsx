import { useState } from "react";
import type { GridItemProps, SecretStatus } from "@om/shared";
import { useRescanSource } from "../api/sources";
import { Button, Dialog, controlClass, useAnnounce } from "../components";
import { SecretField } from "../settings/SecretField";
import { SourceForm } from "../sources/SourceForm";

export interface StepProps {
  secrets: SecretStatus[];
  /** Roving-grid props for focusable items of this step: (local row, column). */
  getGridProps: (row: number, col: number) => GridItemProps;
}

/** The same form as the Sources screen (ARCHITECTURE.md section 9, first-run wizard). */
export function SourceStep({ getGridProps }: StepProps) {
  const [open, setOpen] = useState(false);
  const [added, setAdded] = useState<string[]>([]);
  const rescan = useRescanSource();
  const announce = useAnnounce();
  return (
    <>
      <p className="text-tv-md text-content-muted">
        Un dossier de cet ordinateur ou un partage réseau. Vous pourrez en ajouter d'autres depuis
        l'écran Sources, et cette étape peut être passée.
      </p>
      {added.length > 0 && <p className="mt-4 text-tv-md">Ajoutée(s) : {added.join(", ")}</p>}
      <Button
        className={`${controlClass} mt-4`}
        aria-haspopup="dialog"
        onClick={() => setOpen(true)}
        {...getGridProps(0, 0)}
      >
        {added.length > 0 ? "Ajouter une autre source" : "Ajouter une source"}
      </Button>
      {open && (
        <Dialog title="Ajouter une source" onClose={() => setOpen(false)}>
          <SourceForm
            onCancel={() => setOpen(false)}
            onSaved={(view) => {
              setOpen(false);
              setAdded((prev) => [...prev, view.name]);
              announce(`Source ${view.name} enregistrée`);
              // Its first scan runs while the wizard goes on; errors show on the Sources screen.
              rescan.mutate(view.id);
            }}
          />
        </Dialog>
      )}
    </>
  );
}

export function TmdbStep({ secrets, getGridProps }: StepProps) {
  const status = secrets.find((s) => s.key === "tmdb_api_key");
  return (
    <>
      <p className="text-tv-md text-content-muted">
        Une clé TMDB permet de récupérer affiches et descriptions. Sans elle, la bibliothèque
        fonctionne avec les seuls noms de fichiers.
      </p>
      {status && <SecretField status={status} getGridProps={(col) => getGridProps(0, col)} />}
    </>
  );
}

export function RemoteStep() {
  return (
    <p className="text-tv-md text-content-muted">
      L'adresse de la télécommande et le jumelage du téléphone arriveront avec la télécommande web.
      Cette étape peut être passée.
    </p>
  );
}
