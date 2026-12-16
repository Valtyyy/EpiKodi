import { useState } from "react";
import { useTvApi } from "@om/shared";
import { Dialog } from "../components";
import { VirtualKeyboard } from "../keyboard/VirtualKeyboard";

export interface KeyboardDialogProps {
  label: string;
  initialValue?: string;
  secret?: boolean;
  maxLength?: number;
  /** Opens with the clipboard pasted after the value (Ctrl+V on the field). */
  pasteOnOpen?: boolean;
  onSubmit: (value: string) => void;
  onCancel: () => void;
}

/** Full-screen dialog around the virtual keyboard, which already shows the label. */
export function KeyboardDialog({
  label,
  initialValue = "",
  secret,
  maxLength,
  pasteOnOpen,
  onSubmit,
  onCancel,
}: KeyboardDialogProps) {
  const api = useTvApi();
  const [draft, setDraft] = useState(initialValue);

  function submit() {
    const value = draft;
    // The draft may be a secret: drop it from state before handing it over.
    setDraft("");
    onSubmit(value);
  }

  return (
    <Dialog title={label} titleHidden onClose={onCancel}>
      <VirtualKeyboard
        label={label}
        value={draft}
        onChange={setDraft}
        onSubmit={submit}
        onCancel={onCancel}
        secret={secret}
        maxLength={maxLength}
        readClipboard={api.readClipboardText}
        pasteOnMount={pasteOnOpen}
      />
    </Dialog>
  );
}
