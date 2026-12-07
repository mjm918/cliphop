import { useEffect, useRef } from "react";
import { api } from "./bridge";
import { clipDetail, clipIcon, moving, percent } from "./format";
import { ClipGlyph, CopyIcon } from "./icons";
import { Switch } from "./MainWindow";
import { useAppState, useNow } from "./useAppState";

/** The small panel that opens from the tray icon. */
export function Popover() {
  const { state } = useAppState();
  const now = useNow();
  const panel = useRef<HTMLDivElement>(null);

  useEffect(() => {
    document.documentElement.dataset.os = state.os;
  }, [state.os]);

  // The window is made as tall as what is in it.
  useEffect(() => {
    const element = panel.current;
    if (!element) return;
    const report = () => void api.popoverHeight(Math.ceil(element.getBoundingClientRect().height)).catch(() => {});
    const watcher = new ResizeObserver(report);
    watcher.observe(element);
    report();
    return () => watcher.disconnect();
  }, []);

  const inSession = state.phase === "hosting" || state.phase === "joined" || state.phase === "reconnecting";
  const idle = state.phase === "idle";

  // The big code and the "waiting" screen are in the main window.
  const startHere = () => {
    void api.start().catch(() => {});
    void api.showMain();
  };
  const online = state.devices.filter((d) => d.online).length;
  const recent = state.clips.slice(0, 3);

  return (
    <div ref={panel} className="popover">
      <header className="pop-head">
        <div className="pop-head-text">
          <h1 className="pop-title">ClipHop</h1>
          <div className="pop-status">
            {inSession ? (
              <>
                <span className={state.phase === "reconnecting" ? "dot dot-wait" : "dot"} aria-hidden="true" />
                {state.phase === "reconnecting"
                  ? "Reconnecting…"
                  : `${online} ${online === 1 ? "computer" : "computers"} · ${state.code}`}
              </>
            ) : idle ? (
              "No session"
            ) : state.phase === "starting" ? (
              "Starting…"
            ) : (
              "Joining…"
            )}
          </div>
        </div>
        {inSession && (
          <button type="button" className="icon-button" aria-label="Copy session code" onClick={() => void api.copyCode().catch(() => {})}>
            <CopyIcon />
          </button>
        )}
      </header>

      {recent.length > 0 && (
        <>
          <div className="pop-line" aria-hidden="true" />
          <div className="pop-label">Recent</div>
          {recent.map((clip) => (
            <div key={clip.id} className={clip.on_clipboard ? "pop-clip current" : "pop-clip"}>
              <div className="tile small" aria-hidden="true">
                <ClipGlyph icon={clipIcon(clip)} size={15} />
              </div>
              <div className="row-text">
                <div className="pop-clip-title">{clip.title}</div>
                <div className="row-detail">
                  {moving(clip)
                    ? `${clip.status === "sending" ? "Sending" : "Receiving"} · ${percent(clip.done, clip.total)}%`
                    : clipDetail(clip, state.os, now, true) + (clip.on_clipboard ? " · on clipboard" : "")}
                </div>
              </div>
            </div>
          ))}
        </>
      )}

      <div className="pop-line" aria-hidden="true" />
      {inSession && (
        <div className="pop-setting">
          <div>Share My Clipboard</div>
          <Switch on={state.sharing} label="Share my clipboard" onChange={(on) => void api.setSharing(on)} />
        </div>
      )}
      {idle && (
        <>
          <button type="button" className="pop-item" onClick={startHere}>
            Start a Session
          </button>
          <button type="button" className="pop-item" onClick={() => void api.showMain(true)}>
            Join with a Code…
          </button>
          <div className="pop-line" aria-hidden="true" />
        </>
      )}
      <button type="button" className="pop-item" onClick={() => void api.showMain()}>
        Open ClipHop
      </button>
      <div className="pop-line" aria-hidden="true" />
      {inSession && (
        <button type="button" className="pop-item danger" onClick={() => void api.end()}>
          {state.hosting ? "End Session" : "Leave Session"}
        </button>
      )}
      <button type="button" className="pop-item" onClick={() => void api.quit()}>
        Quit ClipHop
      </button>
    </div>
  );
}
