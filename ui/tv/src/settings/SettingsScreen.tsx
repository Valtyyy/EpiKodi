import { useEffect, useState } from "react";
import {
  errorField,
  formatError,
  toAppError,
  useRovingGrid,
  type AppError,
  type SettingValue,
} from "@om/shared";
import { useSettings, useUpdateSettings } from "../api/settings";
import {
  formWidthClass,
  pageClass,
  pageTitleClass,
  sectionTitleClass,
  useAnnounce,
} from "../components";
import { SettingField } from "./Field";
import { SecretField } from "./SecretField";

const SECRETS_SECTION = "Métadonnées";

export function SettingsScreen() {
  const settings = useSettings();
  const updateSettings = useUpdateSettings();
  const snapshot = settings.data;
  const loadError = settings.error ? formatError(settings.error) : undefined;
  const [errors, setErrors] = useState<Record<string, AppError>>({});
  const announce = useAnnounce();

  const visible = snapshot?.entries.filter((e) => e.descriptor.visible) ?? [];
  const secrets = snapshot?.secrets ?? [];
  const grid = useRovingGrid({
    rowLengths: [...visible.map(() => 1), ...secrets.map(() => 2)],
  });
  const { focusActive } = grid;
  const loaded = snapshot !== undefined;

  useEffect(() => {
    // Only when focus is nowhere: opening this tab from the tab bar keeps it on the tab.
    if (loaded && document.activeElement === document.body) focusActive();
    // Only the first load should grab focus, not every later focus move.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loaded]);

  async function commit(key: string, label: string, value: SettingValue) {
    try {
      await updateSettings.mutateAsync({ changes: [{ key, value }] });
      setErrors((prev) => {
        const next = { ...prev };
        delete next[key];
        return next;
      });
      announce(`${label} enregistré`);
    } catch (err) {
      const e = toAppError(err);
      const shown = new Set(visible.map((v) => v.descriptor.key));
      setErrors((prev) => ({ ...prev, [errorField(e, shown, key)]: e }));
      announce(formatError(e));
    }
  }

  const sections: { name: string; entries: typeof visible }[] = [];
  for (const entry of visible) {
    const name = entry.descriptor.section;
    const group = sections.find((s) => s.name === name);
    if (group) group.entries.push(entry);
    else sections.push({ name, entries: [entry] });
  }

  let row = 0;
  return (
    <main className={`${pageClass} ${formWidthClass}`}>
      <h1 className={pageTitleClass}>Réglages</h1>
      {loadError && <p className="text-danger">{loadError}</p>}
      {snapshot && snapshot.warnings.length > 0 && (
        <ul aria-label="Avertissements" className="rounded-card border-4 border-danger p-6">
          {snapshot.warnings.map((w) => (
            <li key={w.key + w.message} className="text-tv-sm text-danger">
              {w.message}
            </li>
          ))}
        </ul>
      )}
      {sections.map((section) => (
        <section key={section.name} aria-label={section.name} className="flex flex-col">
          <h2 className={`${sectionTitleClass} border-b-[0.75rem] border-surface-raised pb-3`}>
            {section.name}
          </h2>
          {section.entries.map((entry) => {
            const r = row++;
            const key = entry.descriptor.key;
            return (
              <SettingField
                key={key}
                entry={entry}
                error={errors[key]}
                gridProps={grid.getItemProps(r, 0)}
                onCommit={(value) => void commit(key, entry.descriptor.label, value)}
              />
            );
          })}
        </section>
      ))}
      {secrets.length > 0 && (
        <section aria-label={SECRETS_SECTION} className="flex flex-col">
          <h2 className={`${sectionTitleClass} border-b-[0.75rem] border-surface-raised pb-3`}>
            {SECRETS_SECTION}
          </h2>
          {secrets.map((status) => {
            const r = row++;
            return (
              <SecretField
                key={status.key}
                status={status}
                getGridProps={(col) => grid.getItemProps(r, col)}
              />
            );
          })}
        </section>
      )}
    </main>
  );
}
