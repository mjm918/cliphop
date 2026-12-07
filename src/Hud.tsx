import { useEffect, useState } from "react";
import { api, onHud, type Os } from "./bridge";
import { pasteKey } from "./format";
import { Arrive } from "./icons";

/** How long the hint is fully shown before it fades. */
const SHOWN_MS = 2000;

/** The small "Copied from … ⌘V to paste" hint at the bottom of the screen. */
export function Hud() {
  const [os, setOs] = useState<Os>("macos");
  // `turn` changes with every hint, so the animation starts over.
  const [hint, setHint] = useState<{ text: string; turn: number } | null>(null);
  const [leaving, setLeaving] = useState(false);

  useEffect(() => {
    api
      .getState()
      .then((state) => setOs(state.os))
      .catch(() => {});
    return onHud((text) => {
      setLeaving(false);
      setHint((old) => ({ text, turn: (old?.turn ?? 0) + 1 }));
    });
  }, []);

  useEffect(() => {
    if (!hint) return;
    const timer = setTimeout(() => setLeaving(true), SHOWN_MS);
    return () => clearTimeout(timer);
  }, [hint]);

  if (!hint) return null;
  return (
    <div className="hud-stage">
      <div key={hint.turn} className={leaving ? "hud leaving" : "hud"} role="status">
        <div className="hud-icon" aria-hidden="true">
          <Arrive />
        </div>
        <div className="hud-text">{hint.text}</div>
        <div className="hud-key">
          <kbd>{pasteKey(os)}</kbd>to paste
        </div>
      </div>
    </div>
  );
}
