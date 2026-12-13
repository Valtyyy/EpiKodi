const pad = (n: number) => String(n).padStart(2, "0");

function parts(ms: number) {
  const total = Math.max(0, Math.floor(ms / 1000));
  return { h: Math.floor(total / 3600), m: Math.floor((total % 3600) / 60), s: total % 60 };
}

/** « 12:34 », « 1:32:04 »: what the progress bar shows. */
export function clock(ms: number): string {
  const { h, m, s } = parts(ms);
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}

/**
 * « 4 s », « 12 min 4 s », « 1 h 32 »: what a screen reader says. Seconds are dropped from
 * an hour on, they would only slow the sentence down.
 */
export function spokenTime(ms: number): string {
  const { h, m, s } = parts(ms);
  if (h > 0) return m > 0 ? `${h} h ${pad(m)}` : `${h} h`;
  if (m > 0) return s > 0 ? `${m} min ${s} s` : `${m} min`;
  return `${s} s`;
}
