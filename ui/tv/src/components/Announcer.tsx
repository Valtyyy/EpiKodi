import { createContext, useCallback, useContext, useState, type ReactNode } from "react";

export type Politeness = "polite" | "assertive";
export type Announce = (message: string, politeness?: Politeness) => void;

const AnnounceContext = createContext<Announce | null>(null);

interface Message {
  text: string;
  /** Keys the node: remounting it gets identical consecutive messages read again. */
  n: number;
}

const blank: Message = { text: "", n: 0 };

/**
 * Owns the `aria-live` regions of its subtree; components never render their own.
 *
 * The regions are mounted before any message, since a region added together with its
 * text is not announced. Providers nest: a modal dialog carries its own, because
 * `aria-modal` can hide everything outside the dialog from the screen reader, live
 * regions included.
 *
 * Every announcement goes through here. If Orca does not read live regions under
 * WebKitGTK (spike 2.5), the speech-dispatcher fallback (`Announcer` port,
 * ARCHITECTURE.md section 6) plugs in at this single point.
 */
export function AnnouncerProvider({ children }: { children: ReactNode }) {
  const [polite, setPolite] = useState(blank);
  const [assertive, setAssertive] = useState(blank);

  const announce = useCallback<Announce>((text, politeness = "polite") => {
    const set = politeness === "assertive" ? setAssertive : setPolite;
    set((m) => ({ text, n: m.n + 1 }));
  }, []);

  return (
    <AnnounceContext.Provider value={announce}>
      {children}
      <div className="sr-only">
        <p role="status" aria-live="polite" aria-label="Annonces">
          <span key={polite.n}>{polite.text}</span>
        </p>
        <p role="alert" aria-live="assertive" aria-label="Annonces urgentes">
          <span key={assertive.n}>{assertive.text}</span>
        </p>
      </div>
    </AnnounceContext.Provider>
  );
}

/** `assertive` interrupts speech: keep it for what cannot wait (a failure, not a save). */
// eslint-disable-next-line react-refresh/only-export-components -- hook colocated with its provider
export function useAnnounce(): Announce {
  const announce = useContext(AnnounceContext);
  if (!announce) throw new Error("useAnnounce must be used inside <AnnouncerProvider>");
  return announce;
}
