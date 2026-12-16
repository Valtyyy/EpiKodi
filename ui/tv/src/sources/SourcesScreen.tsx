import { useEffect, useId, useState } from "react";
import {
  formatError,
  toAppError,
  useRovingGrid,
  type AppError,
  type GridItemProps,
  type SourceView,
} from "@om/shared";
import { useDeleteSource, useRescanSource, useSources } from "../api/sources";
import {
  Button,
  Dialog,
  FieldError,
  List,
  formWidthClass,
  joinIds,
  pageClass,
  pageTitleClass,
  useAnnounce,
} from "../components";
import { SourceForm } from "./SourceForm";
import { HEALTH_LABEL, TYPE_LABEL, UNMONITORED, lastScanText, scanReportText } from "./labels";

/** Folders and shares with their health: add, edit, test, delete, rescan (C7). */
export function SourcesScreen() {
  const sources = useSources();
  const rescan = useRescanSource();
  const remove = useDeleteSource();
  const announce = useAnnounce();
  const [form, setForm] = useState<{ source?: SourceView }>();
  const [deleting, setDeleting] = useState<SourceView>();
  const [scanning, setScanning] = useState<ReadonlySet<string>>(new Set());
  const [rowErrors, setRowErrors] = useState<Record<string, AppError>>({});

  const list = sources.data ?? [];
  const grid = useRovingGrid({ rowLengths: [1, ...list.map((s) => (s.editable ? 3 : 1))] });
  const { focusActive } = grid;

  // First load, and after a deletion removed the focused row: focus would be lost on <body>.
  useEffect(() => {
    if (sources.data && document.activeElement === document.body) focusActive();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sources.data?.length]);

  function setRowError(id: string, error?: AppError) {
    setRowErrors((prev) => {
      const next = { ...prev };
      if (error) next[id] = error;
      else delete next[id];
      return next;
    });
  }

  async function scan(source: SourceView) {
    setScanning((prev) => new Set(prev).add(source.id));
    setRowError(source.id);
    try {
      announce(scanReportText(source.name, await rescan.mutateAsync(source.id)));
    } catch (err) {
      const e = toAppError(err);
      setRowError(source.id, e);
      announce(`Analyse de ${source.name} : ${formatError(e)}`, "assertive");
    } finally {
      setScanning((prev) => {
        const next = new Set(prev);
        next.delete(source.id);
        return next;
      });
    }
  }

  async function confirmDelete(source: SourceView) {
    try {
      await remove.mutateAsync(source.id);
      setDeleting(undefined);
      announce(`Source ${source.name} supprimée`);
    } catch (err) {
      const e = toAppError(err);
      setDeleting(undefined);
      setRowError(source.id, e);
      announce(formatError(e), "assertive");
    }
  }

  return (
    <main className={`${pageClass} ${formWidthClass}`}>
      <h1 className={pageTitleClass}>Sources</h1>
      {sources.error && !sources.data && (
        <p role="alert" className="text-tv-md text-danger">
          {formatError(sources.error)}
        </p>
      )}
      <div>
        <Button aria-haspopup="dialog" onClick={() => setForm({})} {...grid.getItemProps(0, 0)}>
          Ajouter une source
        </Button>
      </div>
      {sources.data && (
        <List
          label="Sources"
          items={list}
          getKey={(s) => s.id}
          empty="Aucune source. Ajoutez un dossier local ou un partage réseau."
          className="flex flex-col gap-4"
          renderItem={(s, i) => (
            <SourceRow
              source={s}
              scanning={scanning.has(s.id)}
              error={rowErrors[s.id]}
              getGridProps={(col) => grid.getItemProps(i + 1, col)}
              onScan={() => void scan(s)}
              onEdit={() => setForm({ source: s })}
              onDelete={() => setDeleting(s)}
            />
          )}
        />
      )}

      {form && (
        <Dialog
          title={form.source ? `Modifier ${form.source.name}` : "Ajouter une source"}
          onClose={() => setForm(undefined)}
        >
          <SourceForm
            source={form.source}
            onCancel={() => setForm(undefined)}
            onSaved={(view) => {
              setForm(undefined);
              announce(`Source ${view.name} enregistrée`);
              // A new source is empty in the library until its first scan, and a moved
              // one still lists the files of its old location until the next.
              if (form.source?.location_label !== view.location_label) void scan(view);
            }}
          />
        </Dialog>
      )}
      {deleting && (
        <Dialog
          title={`Supprimer ${deleting.name} ?`}
          description="Ses fichiers quittent la médiathèque, avec leur progression. Rien n'est effacé du disque ni du partage."
          onClose={() => setDeleting(undefined)}
        >
          <div className="flex gap-3">
            <Button onClick={() => void confirmDelete(deleting)}>Supprimer</Button>
            <Button onClick={() => setDeleting(undefined)}>Annuler</Button>
          </div>
        </Dialog>
      )}
    </main>
  );
}

interface SourceRowProps {
  source: SourceView;
  scanning: boolean;
  error?: AppError;
  getGridProps: (col: number) => GridItemProps;
  onScan: () => void;
  onEdit: () => void;
  onDelete: () => void;
}

function SourceRow({
  source: s,
  scanning,
  error,
  getGridProps,
  onScan,
  onEdit,
  onDelete,
}: SourceRowProps) {
  const id = useId();
  const health = s.health ? HEALTH_LABEL[s.health] : UNMONITORED;
  const describedBy = joinIds(`${id}-info`, error && `${id}-error`);
  return (
    <div className="flex flex-col gap-3 rounded-panel border-4 border-surface-raised p-8">
      <span className="text-tv-lg font-bold">{s.name}</span>
      <div id={`${id}-info`} className="flex flex-col gap-1">
        <p className="text-tv-sm text-content-muted">
          {TYPE_LABEL[s.source_type]} : {s.location_label}
        </p>
        <p className={`text-tv-md ${s.health === "unreachable" ? "text-danger" : ""}`}>
          État : {health}
          {scanning && " · Analyse en cours…"}
        </p>
        <p className="text-tv-sm text-content-muted">{lastScanText(s.last_scan_at_ms)}</p>
      </div>
      <div className="flex gap-3">
        <Button
          aria-label={`Analyser ${s.name}`}
          aria-describedby={describedBy}
          disabled={scanning}
          onClick={onScan}
          {...getGridProps(0)}
        >
          {scanning ? "Analyse…" : "Analyser"}
        </Button>
        {s.editable && (
          <>
            <Button
              aria-label={`Modifier ${s.name}`}
              aria-describedby={describedBy}
              aria-haspopup="dialog"
              onClick={onEdit}
              {...getGridProps(1)}
            >
              Modifier
            </Button>
            <Button
              aria-label={`Supprimer ${s.name}`}
              aria-describedby={describedBy}
              aria-haspopup="dialog"
              onClick={onDelete}
              {...getGridProps(2)}
            >
              Supprimer
            </Button>
          </>
        )}
      </div>
      {error && <FieldError id={`${id}-error`} error={error} />}
    </div>
  );
}
