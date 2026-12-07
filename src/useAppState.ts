import { useEffect, useState } from "react";
import { api, emptyState, onState, type AppState } from "./bridge";

/** The app's state, kept fresh. `ready` turns true once the first copy arrives. */
export function useAppState(): { state: AppState; ready: boolean } {
  const [state, setState] = useState<AppState>(emptyState);
  const [ready, setReady] = useState(false);

  useEffect(() => {
    let live = true;
    const stop = onState((next) => {
      if (!live) return;
      setState(next);
      setReady(true);
    });
    api
      .getState()
      .then((first) => {
        if (!live) return;
        setState(first);
        setReady(true);
      })
      .catch(() => {});
    return () => {
      live = false;
      stop();
    };
  }, []);

  return { state, ready };
}

/** The time now, refreshed often enough for "2 min ago" labels. */
export function useNow(everyMs = 20_000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), everyMs);
    return () => clearInterval(timer);
  }, [everyMs]);
  return now;
}
