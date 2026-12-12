import { useState } from "react";
import type { GridItemProps } from "@om/shared";
import { controlClass } from "../components";
import { KeyboardDialog } from "./KeyboardDialog";

export interface KeyboardTextButtonProps {
  /** Prefix of this control's own ids. */
  id: string;
  /** Id of the visible label: the button is named by the label, then the value. */
  labelId: string;
  /** Read by the virtual keyboard. */
  label: string;
  value: string;
  describedBy?: string;
  invalid?: boolean;
  locked?: boolean;
  maxLength?: number;
  gridProps: GridItemProps;
  onCommit: (value: string) => void;
}

/**
 * A text field on the TV: a button showing the value, which opens the virtual keyboard.
 * The typed value is committed on « Valider » only.
 */
export function KeyboardTextButton({
  id,
  labelId,
  label,
  value,
  describedBy,
  invalid,
  locked,
  maxLength,
  gridProps,
  onCommit,
}: KeyboardTextButtonProps) {
  const [editing, setEditing] = useState(false);
  return (
    <>
      <button
        type="button"
        aria-labelledby={`${labelId} ${id}-value`}
        aria-describedby={describedBy || undefined}
        aria-invalid={invalid || undefined}
        aria-disabled={locked || undefined}
        aria-haspopup="dialog"
        className={controlClass}
        onClick={() => !locked && setEditing(true)}
        {...gridProps}
      >
        <span id={`${id}-value`}>{value === "" ? "Vide" : value}</span>
      </button>
      {editing && (
        <KeyboardDialog
          label={label}
          initialValue={value}
          maxLength={maxLength}
          onCancel={() => setEditing(false)}
          onSubmit={(next) => {
            setEditing(false);
            onCommit(next);
          }}
        />
      )}
    </>
  );
}
