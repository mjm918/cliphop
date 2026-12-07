import { useEffect, useRef, useState, type ClipboardEvent, type KeyboardEvent, type ReactNode } from "react";
import {
  api,
  onOpenJoin,
  startOnJoin,
  windowControls,
  type AppState,
  type Clip,
  type Device,
  type JoinRequest,
  type Os,
} from "./bridge";
import {
  clipDetail,
  clipIcon,
  moving,
  osName,
  percent,
  progress,
  thisComputer,
  thisComputerInline,
  bytes,
} from "./format";
import { Back, Check, ClipGlyph, Computer, CopyIcon, Lock, Mark } from "./icons";
import { useAppState, useNow } from "./useAppState";

type Screen = "welcome" | "join" | "host" | "live";

export function MainWindow() {
  const { state, ready } = useAppState();
  // Which of the two "no session" screens is up.
  const [joining, setJoining] = useState(startOnJoin);

  useEffect(() => {
    document.documentElement.dataset.os = state.os;
  }, [state.os]);

  // "Join with a Code" in the tray panel lands on the code entry screen.
  useEffect(() => onOpenJoin(() => setJoining(true)), []);

  useEffect(() => {
    if (state.phase === "connecting" || state.phase === "pending") setJoining(true);
    if (state.phase === "hosting" || state.phase === "joined") setJoining(false);
  }, [state.phase]);

  const screen: Screen = (() => {
    switch (state.phase) {
      case "connecting":
      case "pending":
        return "join";
      case "hosting":
        return state.devices.some((d) => !d.me) ? "live" : "host";
      case "joined":
      case "reconnecting":
        return "live";
      default:
        return joining ? "join" : "welcome";
    }
  })();

  const inSession = screen === "host" || screen === "live";
  const request = state.hosting ? state.requests[0] : undefined;

  const leaveJoin = () => {
    setJoining(false);
    if (state.phase !== "idle") void api.end();
    else if (state.notice) void api.clearNotice();
  };

  return (
    <div className="window">
      <Toolbar
        os={state.os}
        title={inSession ? "Session" : screen === "join" ? "Join a Session" : ""}
        onBack={screen === "join" ? leaveJoin : undefined}
        status={inSession ? <Status reconnecting={state.phase === "reconnecting"} /> : null}
      />
      {ready && (
        <main key={screen} className={`screen screen-${screen}`} aria-hidden={request ? true : undefined}>
          {screen === "welcome" && <Welcome state={state} onJoin={() => setJoining(true)} />}
          {screen === "join" && <Join state={state} />}
          {screen === "host" && <Host state={state} />}
          {screen === "live" && <Live state={state} />}
        </main>
      )}
      {request && <AllowDialog key={request.id} request={request} />}
    </div>
  );
}

// ------------------------------------------------------------ toolbar ----

function Toolbar(props: { os: Os; title: string; onBack?: () => void; status: ReactNode }) {
  return (
    <header className="toolbar" data-tauri-drag-region>
      {props.os === "macos" ? <div className="lights-space" /> : <Lights os={props.os} />}
      {props.onBack && (
        <button type="button" className="icon-button back" aria-label="Back" onClick={props.onBack}>
          <Back />
        </button>
      )}
      <div className="toolbar-title">{props.title}</div>
      {props.status}
    </header>
  );
}

/** The red, yellow and green buttons, drawn by us on Windows and Linux. */
function Lights({ os }: { os: Os }) {
  // Windows has no taskbar button to minimize to, so yellow hides the window
  // into the tray, the same as red.
  const tuckAway = os === "windows" ? windowControls.hide : windowControls.minimize;
  return (
    <div className="lights">
      <button type="button" className="light light-close" aria-label="Close" onClick={() => void windowControls.close()}>
        <svg viewBox="0 0 12 12" aria-hidden="true">
          <path d="M3.6 3.6l4.8 4.8M8.4 3.6l-4.8 4.8" />
        </svg>
      </button>
      <button type="button" className="light light-min" aria-label={os === "windows" ? "Hide" : "Minimize"} onClick={() => void tuckAway()}>
        <svg viewBox="0 0 12 12" aria-hidden="true">
          <path d="M3 6h6" />
        </svg>
      </button>
      <span className="light light-off" aria-hidden="true" />
    </div>
  );
}

function Status({ reconnecting }: { reconnecting: boolean }) {
  return (
    <div className="status" role="status">
      <span className={reconnecting ? "dot dot-wait" : "dot"} aria-hidden="true" />
      {reconnecting ? "Reconnecting…" : "Live"}
    </div>
  );
}

// ------------------------------------------------------------ welcome ----

function Welcome({ state, onJoin }: { state: AppState; onJoin: () => void }) {
  const starting = state.phase === "starting";
  return (
    <>
      <div className="welcome-body">
        <div className="hero">
          <div className="app-icon" aria-hidden="true">
            <Mark cover="#2B2B2E" />
          </div>
          <h1 className="hero-title">ClipHop</h1>
          <p className="hero-text">
            Copy on one computer.
            <br />
            Paste on another.
          </p>
        </div>
        <div className="stack">
          <button type="button" className="button primary" disabled={starting} onClick={() => void api.start().catch(() => {})}>
            {starting && <span className="spinner on-accent" aria-hidden="true" />}
            {starting ? "Starting…" : "Start a Session"}
          </button>
          <button
            type="button"
            className="button"
            disabled={starting}
            onClick={() => {
              if (state.notice) void api.clearNotice();
              onJoin();
            }}
          >
            Join with a Code
          </button>
          {state.notice && (
            <p className="note" role="status">
              {state.notice}
            </p>
          )}
        </div>
      </div>
      <footer className="footnote">
        <Lock />
        <p>No account. Only your computers can read it.</p>
      </footer>
    </>
  );
}

// --------------------------------------------------------------- join ----

const EMPTY = ["", "", ""];

function Join({ state }: { state: AppState }) {
  const [typed, setTyped] = useState<string[]>(EMPTY);
  const [shaking, setShaking] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const boxes = useRef<(HTMLInputElement | null)[]>([]);

  const busy = state.phase === "connecting" || state.phase === "pending";
  // While joining, show the code that is being tried.
  const groups = busy && state.code ? state.code.split(" ") : typed;
  const full = groups.join("").length === 12;
  const error = state.notice ?? problem;

  useEffect(() => {
    boxes.current[0]?.focus();
  }, []);

  // A code that did not work: shake the boxes, then empty them.
  useEffect(() => {
    if (!state.notice) return;
    setShaking(true);
    const timer = setTimeout(() => {
      setShaking(false);
      setTyped(EMPTY);
      boxes.current[0]?.focus();
    }, 460);
    return () => clearTimeout(timer);
  }, [state.notice]);

  const forget = () => {
    setProblem(null);
    if (state.notice) void api.clearNotice();
  };

  const change = (index: number, raw: string) => {
    forget();
    const digits = raw.replace(/\D/g, "").slice(0, 4);
    setTyped((old) => old.map((value, i) => (i === index ? digits : value)));
    if (digits.length === 4) boxes.current[index + 1]?.focus();
  };

  const paste = (index: number, event: ClipboardEvent<HTMLInputElement>) => {
    const digits = event.clipboardData.getData("text").replace(/\D/g, "");
    if (digits.length <= 4 - typed[index].length) return; // fits: let it type in
    event.preventDefault();
    forget();
    // A whole code fills every box. A part of one fills from this box on.
    const before = digits.length >= 12 ? "" : typed.slice(0, index).join("").padEnd(index * 4, "0");
    const all = (before + digits).slice(0, 12);
    setTyped([all.slice(0, 4), all.slice(4, 8), all.slice(8, 12)]);
    boxes.current[Math.min(2, Math.floor(all.length / 4))]?.focus();
  };

  const submit = () => {
    if (!full || busy) return;
    setProblem(null);
    api.join(typed.join("")).catch((e) => setProblem(String(e)));
  };

  const keyDown = (index: number, event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Enter") submit();
    if (event.key === "Backspace" && typed[index] === "" && index > 0) {
      event.preventDefault();
      setTyped((old) => old.map((value, i) => (i === index - 1 ? value.slice(0, -1) : value)));
      boxes.current[index - 1]?.focus();
    }
  };

  return (
    <div className="join-body">
      <div className="heading">
        <h1 className="title">Enter the session code</h1>
        <p className="subtitle">It is on the computer that started the session.</p>
      </div>
      <div className={shaking ? "code-boxes shake" : "code-boxes"}>
        {groups.map((value, index) => (
          <input
            key={index}
            ref={(element) => {
              boxes.current[index] = element;
            }}
            className="code-box"
            aria-label={`Digits ${index * 4 + 1} to ${index * 4 + 4}`}
            aria-invalid={error ? true : undefined}
            inputMode="numeric"
            autoComplete="off"
            spellCheck={false}
            maxLength={4}
            disabled={busy}
            value={value}
            onChange={(event) => change(index, event.target.value)}
            onPaste={(event) => paste(index, event)}
            onKeyDown={(event) => keyDown(index, event)}
          />
        ))}
      </div>
      <button type="button" className="button primary wide" disabled={!full || busy} onClick={submit}>
        {busy && <span className="spinner on-accent" aria-hidden="true" />}
        {state.phase === "pending" ? "Waiting for Allow…" : busy ? "Looking for the session…" : "Join"}
      </button>
      {error ? (
        <p className="hint problem" role="alert">
          {error}
        </p>
      ) : (
        <p className="hint">
          {state.phase === "pending"
            ? "Click Allow on the other computer."
            : "The other computer can be on any network."}
        </p>
      )}
    </div>
  );
}

// --------------------------------------------------------------- host ----

function Host({ state }: { state: AppState }) {
  return (
    <div className="host-body">
      <div className="code-block">
        <div className="label">Session code</div>
        <h1 className="big-code">{state.code}</h1>
        <p className="subtitle">Type this code on your other computer.</p>
        <CopyCode />
      </div>
      <section className="section">
        <h2 className="section-title">Computers</h2>
        <div className="group">
          <div className="row">
            <div className="tile" aria-hidden="true">
              <Computer os={state.os} size={18} weight={1.8} />
            </div>
            <div className="row-text">
              <div className="row-title">{state.name}</div>
              <div className="row-detail">{thisComputer(state.os)}</div>
            </div>
            <span className="dot" aria-hidden="true" />
          </div>
          <div className="divider" aria-hidden="true" />
          <div className="row waiting">
            <span className="tile clear" aria-hidden="true">
              <span className="spinner" />
            </span>
            <span>Waiting for another computer…</span>
          </div>
        </div>
      </section>
      <footer className="bar">
        <p>The session stays on while {thisComputerInline(state.os)} is on.</p>
        <button type="button" className="small-button danger" onClick={() => void api.end()}>
          End Session
        </button>
      </footer>
    </div>
  );
}

function CopyCode() {
  const [copied, flash] = useFlash();
  return (
    <button
      type="button"
      className="small-button with-icon"
      onClick={() => void api.copyCode().then(flash).catch(() => {})}
    >
      {copied ? <Check size={13} /> : <CopyIcon />}
      {copied ? "Copied" : "Copy Code"}
    </button>
  );
}

/** True for a moment after `flash` is called. */
function useFlash(ms = 1600): [boolean, () => void] {
  const [on, setOn] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  const flash = () => {
    setOn(true);
    clearTimeout(timer.current);
    timer.current = setTimeout(() => setOn(false), ms);
  };
  return [on, flash];
}

// --------------------------------------------------------------- live ----

function Live({ state }: { state: AppState }) {
  const now = useNow();
  const [copied, flash] = useFlash();
  const others = state.devices.filter((d) => !d.me && d.online).length;

  return (
    <div className="live-body">
      <div className={state.devices.length > 3 ? "people many" : "people"}>
        {state.devices.map((device) => (
          <Person key={device.id} device={device} os={state.os} />
        ))}
      </div>

      <div className="group">
        <div className="setting">
          <div className="setting-name">Session Code</div>
          <div className="setting-code">{state.code}</div>
          <button
            type="button"
            className="icon-button tiny"
            aria-label="Copy session code"
            onClick={() => void api.copyCode().then(flash).catch(() => {})}
          >
            {copied ? <Check size={13} /> : <CopyIcon />}
          </button>
        </div>
        <div className="divider flush" aria-hidden="true" />
        <div className="setting">
          <div className="setting-name">Share My Clipboard</div>
          <div className="setting-value">{state.sharing ? "On" : "Paused"}</div>
          <Switch on={state.sharing} label="Share my clipboard" onChange={(on) => void api.setSharing(on)} />
        </div>
      </div>

      <section className="section recent">
        <h2 className="section-title">Recent</h2>
        <div className="group scroll">
          {state.clips.length === 0 ? (
            <div className="empty">
              {others > 0 ? "Nothing copied yet." : "Waiting for the other computer to come back."}
            </div>
          ) : (
            state.clips.map((clip, index) => (
              <div key={clip.id} className="clip-slot">
                {index > 0 && <div className="divider" aria-hidden="true" />}
                <ClipRow clip={clip} os={state.os} now={now} />
              </div>
            ))
          )}
        </div>
      </section>

      <footer className="bar">
        <p>
          Copy text or files here.
          <br />
          Paste on any computer.
        </p>
        <EndButton hosting={state.hosting} others={state.devices.length - 1} />
      </footer>
    </div>
  );
}

function Person({ device, os }: { device: Device; os: Os }) {
  return (
    <div className={device.online ? "person" : "person away"}>
      <div className="avatar" aria-hidden="true">
        <Computer os={device.os} />
        <span className={device.online ? "badge" : "badge off"} />
      </div>
      <div className="person-name">{device.name}</div>
      <div className="person-detail">
        {device.me ? thisComputer(os) : device.online ? osName(device.os) : "Not connected"}
      </div>
    </div>
  );
}

export function Switch(props: { on: boolean; label: string; onChange: (on: boolean) => void }) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={props.on}
      aria-label={props.label}
      className={props.on ? "switch on" : "switch"}
      onClick={() => props.onChange(!props.on)}
    >
      <span className="knob" aria-hidden="true" />
    </button>
  );
}

function ClipRow({ clip, os, now }: { clip: Clip; os: Os; now: number }) {
  const busy = moving(clip);
  return (
    <div className={busy ? "row clip tall" : "row clip"}>
      <div className="tile" aria-hidden="true">
        <ClipGlyph icon={clipIcon(clip)} />
      </div>
      {busy ? (
        <div className="row-text">
          <div className="row-split">
            <div className="row-title">{clip.title}</div>
            <div className="row-count">{progress(clip.done, clip.total)}</div>
          </div>
          <div
            className="meter"
            role="img"
            aria-label={`${clip.status === "sending" ? "Sending" : `Receiving from ${clip.origin}`}, ${percent(clip.done, clip.total)} percent done`}
          >
            <div className="meter-fill" style={{ width: `${percent(clip.done, clip.total)}%` }} />
          </div>
        </div>
      ) : (
        <div className="row-text">
          <div className="row-title">{clip.title}</div>
          <div className={clip.status === "failed" ? "row-detail problem" : "row-detail"}>
            {clip.status === "failed"
              ? clip.mine
                ? "Could not be sent"
                : "Could not be received"
              : clip.status === "confirm"
                ? `${bytes(clip.size)} · Big. Send it to the other computers?`
                : clipDetail(clip, os, now)}
          </div>
        </div>
      )}
      {clip.status === "confirm" && (
        <button type="button" className="small-button compact" onClick={() => void api.sendWaiting(clip.id).catch(() => {})}>
          Send
        </button>
      )}
      {clip.on_clipboard && !busy && (
        <div className="on-clipboard">
          <Check />
          On Clipboard
        </div>
      )}
    </div>
  );
}

/** Ends or leaves the session. A host with others connected is asked twice. */
function EndButton({ hosting, others }: { hosting: boolean; others: number }) {
  const [sure, setSure] = useState(false);
  useEffect(() => {
    if (!sure) return;
    const timer = setTimeout(() => setSure(false), 3500);
    return () => clearTimeout(timer);
  }, [sure]);

  const click = () => {
    if (hosting && others > 0 && !sure) setSure(true);
    else void api.end();
  };
  return (
    <button type="button" className="small-button danger" onClick={click}>
      {!hosting ? "Leave Session" : sure ? "End for Everyone?" : "End Session"}
    </button>
  );
}

// -------------------------------------------------------------- allow ----

function AllowDialog({ request }: { request: JoinRequest }) {
  const allow = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    allow.current?.focus();
  }, []);
  return (
    <div className="scrim">
      <div className="dialog" role="alertdialog" aria-modal="true" aria-labelledby="allow-title" aria-describedby="allow-text">
        <div className="dialog-icon" aria-hidden="true">
          <Computer os={request.os} size={30} weight={1.6} />
        </div>
        <h1 id="allow-title" className="dialog-title">
          “{request.name}” wants to join
        </h1>
        <p id="allow-text" className="dialog-text">
          Allow it only if this is your computer. It will get everything you copy.
        </p>
        <div className="dialog-buttons">
          <button type="button" className="button medium" onClick={() => void api.answerJoin(request.id, false)}>
            Don’t Allow
          </button>
          <button ref={allow} type="button" className="button medium primary" onClick={() => void api.answerJoin(request.id, true)}>
            Allow
          </button>
        </div>
      </div>
    </div>
  );
}
