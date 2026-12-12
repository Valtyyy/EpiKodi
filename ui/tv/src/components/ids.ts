/** `aria-describedby` from the ids that apply; `undefined` when none does. */
export function joinIds(...ids: (string | false | null | undefined)[]): string | undefined {
  return ids.filter(Boolean).join(" ") || undefined;
}
