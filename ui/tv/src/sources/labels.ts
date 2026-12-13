import type { ScanReport, SourceHealth, SourceType } from "@om/shared";

export const HEALTH_LABEL: Record<SourceHealth, string> = {
  online: "En ligne",
  slow: "Lente",
  unreachable: "Injoignable",
};

/** A source without a registered provider: saved, but nothing watches it. */
export const UNMONITORED = "Non surveillée";

export const TYPE_LABEL: Record<SourceType, string> = {
  local: "Dossier local",
  smb: "Partage réseau",
  extension: "Extension",
};

export function lastScanText(ms: number | null): string {
  if (ms === null) return "Jamais analysée";
  const date = new Date(ms).toLocaleString("fr-FR", { dateStyle: "short", timeStyle: "short" });
  return `Dernière analyse : ${date}`;
}

export function scanReportText(name: string, r: ScanReport): string {
  const parts = [`${r.added} ajouté(s)`, `${r.modified} modifié(s)`];
  if (r.restored > 0) parts.push(`${r.restored} retrouvé(s)`);
  parts.push(`${r.marked_missing} absent(s)`);
  if (r.purged > 0) parts.push(`${r.purged} retiré(s)`);
  if (r.recognized > 0) parts.push(`${r.recognized} reconnu(s)`);
  return `Analyse de ${name} terminée : ${parts.join(", ")}.`;
}
