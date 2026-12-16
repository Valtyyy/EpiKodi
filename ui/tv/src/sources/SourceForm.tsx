import { useEffect, useId, useState } from "react";
import {
  errorField,
  formatError,
  toAppError,
  useRovingGrid,
  useTvApi,
  type AppError,
  type ConnectionTest,
  type GridItemProps,
  type SourceDraft,
  type SourceView,
} from "@om/shared";
import { useStoreSource } from "../api/sources";
import { Button, FieldError, joinIds, useAnnounce } from "../components";
import { pasteKeyHandler } from "../keyboard/paste";
import { KeyboardDialog } from "../settings/KeyboardDialog";
import { KeyboardTextButton } from "../settings/KeyboardTextButton";
import { TYPE_LABEL } from "./labels";

type Kind = "local" | "smb";
type TextKey = "name" | "path" | "host" | "port" | "share" | "folder" | "domain" | "user";

interface FieldSpec {
  label: string;
  hint?: string;
  maxLength?: number;
}

// Keys are the `field` names of the Rust validation errors (crates/core/src/source_service.rs).
const FIELDS: Record<TextKey, FieldSpec> = {
  name: { label: "Nom", maxLength: 100 },
  path: { label: "Chemin du dossier", hint: "Chemin complet, par exemple /media/films" },
  host: { label: "Serveur", hint: "Nom ou adresse IP, par exemple nas.local" },
  port: { label: "Port", hint: "Vide : 445, le port SMB standard", maxLength: 5 },
  share: { label: "Partage", hint: "Nom du partage, par exemple Media" },
  folder: { label: "Dossier dans le partage", hint: "Facultatif. Vide : tout le partage" },
  domain: { label: "Domaine", hint: "Facultatif" },
  user: { label: "Utilisateur", hint: "Vide : accès invité" },
};

const KIND_FIELDS: Record<Kind, TextKey[]> = {
  local: ["name", "path"],
  smb: ["name", "host", "port", "share", "folder", "domain", "user"],
};

const PASSWORD = "Mot de passe";

/** A test result other than refused credentials, which show under their field. */
function resultText(r: ConnectionTest): string {
  return r.status === "online" ? r.message : `Non vérifié : ${r.message}`;
}

function initialValues(source?: SourceView): Record<TextKey, string> {
  const values: Record<TextKey, string> = {
    name: source?.name ?? "",
    path: "",
    host: "",
    port: "",
    share: "",
    folder: "",
    domain: "",
    user: "",
  };
  const s = source?.settings;
  if (s?.kind === "local") values.path = s.path;
  if (s?.kind === "smb") Object.assign(values, { ...s, port: s.port === "445" ? "" : s.port });
  return values;
}

export interface SourceFormProps {
  /** The source to edit; absent to add one. */
  source?: SourceView;
  /** Already in the cached list. The form usually closes here, so the caller announces. */
  onSaved: (view: SourceView) => void;
  onCancel: () => void;
}

/**
 * Add or edit form. Rust validates every field and names the one at fault; the form only
 * shows each error under its field. The password is write-only (C7): kept in a ref, sent
 * on save or test, never rendered, and a stored one is never read back.
 */
export function SourceForm({ source, onSaved, onCancel }: SourceFormProps) {
  const api = useTvApi();
  const storeSource = useStoreSource();
  const announce = useAnnounce();
  const id = useId();
  const editing = source !== undefined;

  const [kind, setKind] = useState<Kind>(source?.settings?.kind ?? "local");
  const [values, setValues] = useState(() => initialValues(source));
  const [errors, setErrors] = useState<Record<string, AppError>>({});
  const [result, setResult] = useState<ConnectionTest>();
  const [busy, setBusy] = useState<"test" | "save">();
  const [passwordOpen, setPasswordOpen] = useState<false | "type" | "paste">(false);
  // Write-only (C7): sent on test or save, never rendered. Kept out of `useMutation`,
  // whose cache would hold it after the call.
  const [password, setPassword] = useState<string>();
  const typed = password !== undefined;

  const fields = KIND_FIELDS[kind];
  const smb = kind === "smb";
  const guest = values.user.trim() === "";
  const grid = useRovingGrid({ rowLengths: [2, ...fields.map(() => 1), ...(smb ? [2] : []), 3] });
  const { focusActive } = grid;

  useEffect(() => {
    focusActive();
    // Only on open: later renders must not pull focus back.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  function draft(): SourceDraft {
    const v = values;
    return {
      name: v.name,
      settings:
        kind === "local"
          ? { kind, path: v.path }
          : {
              kind,
              host: v.host,
              port: v.port,
              share: v.share,
              folder: v.folder,
              domain: v.domain,
              user: v.user,
            },
    };
  }

  /** Any change makes the last test meaningless and clears that field's error. */
  function changed(key: string) {
    setResult(undefined);
    setErrors((prev) => {
      const next = { ...prev };
      delete next[key];
      return next;
    });
  }

  function labelOf(field: string): string {
    if (field === "password") return PASSWORD;
    return FIELDS[field as TextKey]?.label ?? "";
  }

  function showError(err: unknown) {
    const e = toAppError(err);
    const shown = new Set<string>([...fields, ...(smb ? ["password"] : [])]);
    const field = errorField(e, shown, "form");
    setErrors({ [field]: e });
    const label = labelOf(field);
    announce(label ? `${label} : ${formatError(e)}` : formatError(e), "assertive");
  }

  async function test() {
    if (busy) return;
    setBusy("test");
    setResult(undefined);
    try {
      const r = await api.testSource(draft(), guest ? undefined : password, source?.id);
      setResult(r);
      if (r.status === "credentials_refused") {
        showError({
          code: "credentials_refused",
          message: r.message,
          field: r.field ?? "password",
          suggestion: r.suggestion,
        });
      } else {
        setErrors({});
        announce(resultText(r));
      }
    } catch (err) {
      showError(err);
    } finally {
      setBusy(undefined);
    }
  }

  async function save() {
    if (busy) return;
    setBusy("save");
    try {
      const pw = guest ? undefined : password;
      const view = source
        ? await api.updateSource(source.id, draft(), pw)
        : await api.createSource(draft(), pw);
      setPassword(undefined);
      storeSource(view);
      onSaved(view);
    } catch (err) {
      showError(err);
    } finally {
      setBusy(undefined);
    }
  }

  const storedPassword = editing && source.has_password && source.settings?.kind === "smb";
  let passwordState = "Aucun mot de passe";
  if (guest) passwordState = "Accès invité : aucun mot de passe";
  else if (typed) passwordState = "Saisi, envoyé à l'enregistrement";
  else if (storedPassword) passwordState = "Enregistré";
  const passwordAction = typed || storedPassword ? "Remplacer" : "Saisir";

  let row = 1;
  return (
    <div className="flex flex-col gap-2">
      <div role="group" aria-labelledby={`${id}-kind`} className="flex flex-col gap-2 py-2">
        <span id={`${id}-kind`} className="text-tv-md">
          Type de source
        </span>
        <div className="flex gap-3">
          {(["local", "smb"] as const).map((k, col) => (
            <Button
              key={k}
              aria-pressed={kind === k}
              disabled={editing}
              aria-describedby={joinIds(editing && `${id}-kind-fixed`)}
              onClick={() => {
                setKind(k);
                setResult(undefined);
                setErrors({});
              }}
              {...grid.getItemProps(0, col)}
            >
              {TYPE_LABEL[k]}
            </Button>
          ))}
        </div>
        {editing && (
          <p id={`${id}-kind-fixed`} className="text-tv-sm text-content-muted">
            Le type d'une source ne change pas après l'ajout.
          </p>
        )}
        {errors.kind && <FieldError id={`${id}-kind-error`} error={errors.kind} />}
      </div>

      {fields.map((key) => (
        <TextField
          key={key}
          id={`${id}-${key}`}
          spec={FIELDS[key]}
          value={values[key]}
          error={errors[key]}
          gridProps={grid.getItemProps(row++, 0)}
          onCommit={(value) => {
            setValues((prev) => ({ ...prev, [key]: value }));
            changed(key);
          }}
        />
      ))}

      {smb && (
        <div className="flex flex-col gap-2 py-2">
          <span id={`${id}-pw-label`} className="text-tv-md">
            {PASSWORD}
          </span>
          <p id={`${id}-pw-state`} className="text-tv-md">
            {passwordState}
          </p>
          <div className="flex gap-3">
            <Button
              aria-label={`${passwordAction} le mot de passe`}
              aria-describedby={joinIds(`${id}-pw-state`, errors.password && `${id}-pw-error`)}
              aria-invalid={errors.password ? true : undefined}
              aria-haspopup="dialog"
              disabled={guest}
              onClick={() => setPasswordOpen("type")}
              {...grid.getItemProps(row, 0)}
              onKeyDown={pasteKeyHandler(
                guest ? undefined : () => setPasswordOpen("paste"),
                grid.getItemProps(row, 0).onKeyDown,
              )}
            >
              {passwordAction}
            </Button>
            <Button
              aria-label="Effacer le mot de passe saisi"
              aria-describedby={`${id}-pw-state`}
              disabled={!typed}
              onClick={() => {
                setPassword(undefined);
                changed("password");
                announce("Saisie du mot de passe effacée");
              }}
              {...grid.getItemProps(row++, 1)}
            >
              Effacer la saisie
            </Button>
          </div>
          {errors.password && <FieldError id={`${id}-pw-error`} error={errors.password} />}
        </div>
      )}

      <div className="mt-4 flex gap-3">
        <Button
          aria-describedby={joinIds(result && `${id}-result`)}
          disabled={busy !== undefined}
          onClick={() => void test()}
          {...grid.getItemProps(row, 0)}
        >
          {busy === "test" ? "Test en cours…" : "Tester la connexion"}
        </Button>
        <Button
          aria-describedby={joinIds(errors.form && `${id}-form-error`)}
          disabled={busy !== undefined}
          onClick={() => void save()}
          {...grid.getItemProps(row, 1)}
        >
          {busy === "save" ? "Enregistrement…" : "Enregistrer"}
        </Button>
        <Button onClick={onCancel} {...grid.getItemProps(row, 2)}>
          Annuler
        </Button>
      </div>
      {result && result.status !== "credentials_refused" && (
        <div id={`${id}-result`} className="flex flex-col gap-1">
          <p className="text-tv-md">{resultText(result)}</p>
          {result.suggestion && <p className="text-tv-sm text-content">{result.suggestion}</p>}
        </div>
      )}
      {errors.form && <FieldError id={`${id}-form-error`} error={errors.form} />}

      {passwordOpen && (
        <KeyboardDialog
          label={PASSWORD}
          secret
          pasteOnOpen={passwordOpen === "paste"}
          onCancel={() => setPasswordOpen(false)}
          onSubmit={(value) => {
            setPasswordOpen(false);
            setPassword(value);
            changed("password");
          }}
        />
      )}
    </div>
  );
}

interface TextFieldProps {
  id: string;
  spec: FieldSpec;
  value: string;
  error?: AppError;
  gridProps: GridItemProps;
  onCommit: (value: string) => void;
}

function TextField({ id, spec, value, error, gridProps, onCommit }: TextFieldProps) {
  return (
    <div className="flex flex-col gap-2 py-2">
      <span id={`${id}-label`} className="text-tv-md">
        {spec.label}
      </span>
      {spec.hint && (
        <p id={`${id}-hint`} className="text-tv-sm text-content-muted">
          {spec.hint}
        </p>
      )}
      <KeyboardTextButton
        id={id}
        labelId={`${id}-label`}
        label={spec.label}
        value={value}
        describedBy={joinIds(spec.hint && `${id}-hint`, error && `${id}-error`)}
        invalid={error !== undefined}
        maxLength={spec.maxLength}
        gridProps={gridProps}
        onCommit={onCommit}
      />
      {error && <FieldError id={`${id}-error`} error={error} />}
    </div>
  );
}
