import type { AppError } from "@om/shared";

export interface FieldErrorProps {
  /** Referenced by the control's `aria-describedby`, so the error is read with it. */
  id: string;
  error: AppError;
}

/**
 * An error under its field: what went wrong, then how to fix it, on separate lines so
 * the correction stands out. Read with the control when it takes focus.
 */
export function FieldError({ id, error }: FieldErrorProps) {
  return (
    <div id={id} className="flex flex-col gap-1">
      <p className="text-tv-sm text-danger">{error.message}</p>
      {error.suggestion && <p className="text-tv-sm text-content">{error.suggestion}</p>}
    </div>
  );
}
