// Small helpers for motion: things that play a closing motion before they
// go, and icons and words that swap in place.
//
// The lengths of time here match the ones in `styles.css`.

import { useEffect, useState, type ReactNode } from "react";

/** How long a menu or a question takes to close. */
export const CLOSE_MS = 150;
/** How long a screen takes to leave. */
export const PAGE_OUT_MS = 200;

/**
 * Keeps a thing on screen for a moment after it is gone, so it can play its
 * closing motion. `leaving` is true during that moment.
 */
export function useLingering<T>(value: T | undefined, ms = CLOSE_MS): { shown: T | undefined; leaving: boolean } {
  const [kept, setKept] = useState(value);
  if (value !== undefined && value !== kept) setKept(value);

  useEffect(() => {
    if (value !== undefined || kept === undefined) return;
    const timer = setTimeout(() => setKept(undefined), ms);
    return () => clearTimeout(timer);
  }, [value, kept, ms]);

  return { shown: value ?? kept, leaving: value === undefined && kept !== undefined };
}

/** Two icons in one place. The second one shows while `on` is true. */
export function IconSwap({ on, first, second }: { on: boolean; first: ReactNode; second: ReactNode }) {
  return (
    <span className="icon-swap" data-state={on ? "b" : "a"} aria-hidden="true">
      <span className="icon-swap-icon" data-icon="a">
        {first}
      </span>
      <span className="icon-swap-icon" data-icon="b">
        {second}
      </span>
    </span>
  );
}

/** Words that change in place. New words come in softly from below. */
export function Swap({ children }: { children: string }) {
  return (
    <span key={children} className="swap">
      {children}
    </span>
  );
}
