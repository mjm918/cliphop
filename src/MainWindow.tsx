import {
  useEffect,
  useRef,
  useState,
  type ClipboardEvent,
  type CSSProperties,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";
import {
  api,
  appVersion,
  onOpenJoin,
  onPanelOpen,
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
import { Back, Check, ClipGlyph, Computer, CopyIcon, Lock, Mark, More } from "./icons";
import { IconSwap, PAGE_OUT_MS, Swap, useLingering } from "./motion";
import { useAppState, useNow } from "./useAppState";

type Screen = "welcome" | "join" | "host" | "live";

/** Where each screen sits, from left to right. Going to a screen further
 *  right slides forward. Going to one further left slides back. */
const PLACE: Record<Screen, number> = { welcome: 0, join: 1, host: 1, live: 2 };

/** A place in a row of things that come in one after the other. */
const turn = (place: number) => ({ "--i": place }) as CSSProperties;

export function MainWindow() {
  const { state, ready } = useAppState();
  // Which of the two "no session" screens is up.
  const [joining, setJoining] = useState(startOnJoin);
  // Goes up each time the tray panel opens, to play the opening motion again.
  const [opened, setOpened] = useState(0);

  useEffect(() => {
    document.documentElement.dataset.os = state.os;
  }, [state.os]);

  useEffect(() => onOpenJoin(() => setJoining(true)), []);
  useEffect(() => onPanelOpen(() => setOpened((count) => count + 1)), []);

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
  const busy = state.phase === "connecting" || state.phase === "pending";
  const waiting = state.hosting ? state.requests[0] : undefined;
  // The question stays up for a moment after the answer, to fade out.
  const { shown: request, leaving: answered } = useLingering(waiting);

  const leaveJoin = () => {
    setJoining(false);
    if (state.phase !== "idle") void api.end();
    else if (state.notice) void api.clearNotice();
  };

  // Esc goes back from the code entry screen, and puts the panel away from
  // anywhere else. Linux has a normal window, so Esc does nothing there.
  useEffect(() => {
    if (state.os === "linux") return;
    const key = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "Escape" || waiting) return;
      if (screen === "join" && !busy) leaveJoin();
      else void api.hideMain();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  });

  return (
    <div className="window" data-opened={opened % 2}>
      <div className="panel-body">
        <Toolbar
          os={state.os}
          title={inSession ? "Session" : screen === "join" ? "Join a Session" : ""}
          onBack={screen === "join" ? leaveJoin : undefined}
          status={inSession ? <Status reconnecting={state.phase === "reconnecting"} /> : null}
        />
        {ready && (
          <Screens screen={screen} state={state} hidden={Boolean(request)} onJoin={() => setJoining(true)} />
        )}
      </div>
      {request && <AllowDialog key={request.id} request={request} closing={answered} />}
    </div>
  );
}

// ------------------------------------------------------------ screens ----

/**
 * Shows the screen that is up now. When it changes, the old screen stays
 * for a moment and slides out while the new one slides in.
 */
function Screens(props: { screen: Screen; state: AppState; hidden: boolean; onJoin: () => void }) {
  const [current, setCurrent] = useState(props.screen);
  const [leaving, setLeaving] = useState<{ screen: Screen; state: AppState } | null>(null);
  const [dir, setDir] = useState<"none" | "forward" | "back">("none");
  // What the screen on show was last drawn with. A screen that is leaving
  // keeps this, so a session that just ended does not go blank on its way out.
  const drawn = useRef(props.state);

  if (props.screen !== current) {
    setLeaving({ screen: current, state: drawn.current });
    setDir(PLACE[props.screen] >= PLACE[current] ? "forward" : "back");
    setCurrent(props.screen);
  }

  useEffect(() => {
    drawn.current = props.state;
  });

  useEffect(() => {
    if (!leaving) return;
    const timer = setTimeout(() => setLeaving(null), PAGE_OUT_MS);
    return () => clearTimeout(timer);
  }, [leaving]);

  const pages = [{ screen: current, state: props.state, out: false }];
  if (leaving && leaving.screen !== current) pages.unshift({ ...leaving, out: true });

  return (
    <div className="screens" data-dir={dir} aria-hidden={props.hidden ? true : undefined}>
      {pages.map((page) => (
        <main
          key={page.screen}
          className={page.out ? `screen screen-${page.screen} leaving` : `screen screen-${page.screen}`}
          aria-hidden={page.out ? true : undefined}
          inert={page.out}
        >
          {page.screen === "welcome" && <Welcome state={page.state} onJoin={props.onJoin} />}
          {page.screen === "join" && <Join state={page.state} />}
          {page.screen === "host" && <Host state={page.state} />}
          {page.screen === "live" && <Live state={page.state} />}
        </main>
      ))}
    </div>
  );
}

// ------------------------------------------------------------ toolbar ----

function Toolbar(props: { os: Os; title: string; onBack?: () => void; status: ReactNode }) {
  // Linux has a normal window: it can be dragged, and it has window buttons.
  const framed = props.os === "linux";
  return (
    <header className="toolbar" data-tauri-drag-region={framed ? "" : undefined}>
      {framed && <Lights />}
      {props.onBack && (
        <button type="button" className="icon-button back" aria-label="Back" onClick={props.onBack}>
          <Back />
        </button>
      )}
      <div key={props.title} className="toolbar-title">
        {props.title}
      </div>
      {props.status}
      <MoreMenu />
    </header>
  );
}

/** The red and yellow window buttons, drawn by us on Linux. */
function Lights() {
  return (
    <div className="lights">
      <button type="button" className="light light-close" aria-label="Close" onClick={() => void windowControls.close()}>
        <svg viewBox="0 0 12 12" aria-hidden="true">
          <path d="M3.6 3.6l4.8 4.8M8.4 3.6l-4.8 4.8" />
        </svg>
      </button>
      <button type="button" className="light light-min" aria-label="Minimize" onClick={() => void windowControls.minimize()}>
        <svg viewBox="0 0 12 12" aria-hidden="true">
          <path d="M3 6h6" />
        </svg>
      </button>
      <span className="light light-off" aria-hidden="true" />
    </div>
  );
}

/** The three-dot menu: which version this is, and Quit. */
function MoreMenu() {
  const [open, setOpen] = useState(false);
  const { shown, leaving } = useLingering(open ? true : undefined);
  const [version, setVersion] = useState("");
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void appVersion()
      .then(setVersion)
      .catch(() => {});
    // The panel was put away with the menu open: start closed next time.
    return onPanelOpen(() => setOpen(false));
  }, []);

  useEffect(() => {
    if (!open) return;
    const away = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    const key = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "Escape") return;
      // Esc closes the menu only, not the whole panel.
      event.stopPropagation();
      setOpen(false);
    };
    document.addEventListener("pointerdown", away);
    document.addEventListener("keydown", key, true);
    return () => {
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("keydown", key, true);
    };
  }, [open]);

  return (
    <div className="more" ref={root}>
      <button
        type="button"
        className="icon-button quiet"
        aria-label="More"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((was) => !was)}
      >
        <More />
      </button>
      {shown && (
        <div className={leaving ? "menu closing" : "menu"} role="menu">
          <div className="menu-note">ClipHop {version}</div>
          <div className="menu-line" aria-hidden="true" />
          <button type="button" role="menuitem" className="menu-item" onClick={() => void api.quit()}>
            Quit ClipHop
          </button>
        </div>
      )}
    </div>
  );
}

function Status({ reconnecting }: { reconnecting: boolean }) {
  return (
    <div className="status" role="status">
      <span className={reconnecting ? "dot dot-wait" : "dot"} aria-hidden="true" />
      <Swap>{reconnecting ? "Reconnecting…" : "Live"}</Swap>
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
          <div className="app-icon rise" style={turn(0)} aria-hidden="true">
            <Mark cover="#2B2B2E" />
          </div>
          <h1 className="hero-title rise" style={turn(1)}>
            ClipHop
          </h1>
          <p className="hero-text rise" style={turn(2)}>
            Copy on one computer.
            <br />
            Paste on another.
          </p>
        </div>
        <div className="stack">
          <button
            type="button"
            className="button primary rise"
            style={turn(3)}
            disabled={starting}
            onClick={() => void api.start().catch(() => {})}
          >
            {starting && <span className="spinner on-accent" aria-hidden="true" />}
            <Swap>{starting ? "Starting…" : "Start a Session"}</Swap>
          </button>
          <button
            type="button"
            className="button rise"
            style={turn(4)}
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
      <footer className="footnote rise" style={turn(5)}>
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
  const hint =
    state.phase === "pending" ? "Click Allow on the other computer." : "The other computer can be on any network.";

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
      <div className="heading rise" style={turn(0)}>
        <h1 className="title">Enter the session code</h1>
        <p className="subtitle">It is on the computer that started the session.</p>
      </div>
      {/* Two boxes, so the shake does not start the coming-in motion again. */}
      <div className={shaking ? "shake" : undefined}>
        <div className="code-boxes rise" style={turn(1)}>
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
      </div>
      <button
        type="button"
        className="button primary wide rise"
        style={turn(2)}
        disabled={!full || busy}
        onClick={submit}
      >
        {busy && <span className="spinner on-accent" aria-hidden="true" />}
        <Swap>{state.phase === "pending" ? "Waiting for Allow…" : busy ? "Looking for the session…" : "Join"}</Swap>
      </button>
      <div className="rise" style={turn(3)}>
        {error ? (
          <p key={error} className="hint problem swap-block" role="alert">
            {error}
          </p>
        ) : (
          <p key={hint} className="hint swap-block">
            {hint}
          </p>
        )}
      </div>
    </div>
  );
}

// --------------------------------------------------------------- host ----

function Host({ state }: { state: AppState }) {
  return (
    <div className="host-body">
      <div className="code-block">
        <div className="label rise" style={turn(0)}>
          Session code
        </div>
        <BigCode code={state.code ?? ""} />
        <p className="subtitle rise" style={turn(3)}>
          Type this code on your other computer.
        </p>
        <div className="rise" style={turn(4)}>
          <CopyCode />
        </div>
      </div>
      <section className="section rise" style={turn(5)}>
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
      <footer className="bar rise" style={turn(6)}>
        <p>The session stays on while {thisComputerInline(state.os)} is on.</p>
        <button type="button" className="small-button danger" onClick={() => void api.end()}>
          End Session
        </button>
      </footer>
    </div>
  );
}

/** The session code. Its three groups of digits come in one after the other. */
function BigCode({ code }: { code: string }) {
  return (
    <h1 className="big-code">
      {code.split(" ").map((group, index) => (
        <span key={index}>
          {index > 0 && " "}
          <span className="code-group" style={turn(index)}>
            {group}
          </span>
        </span>
      ))}
    </h1>
  );
}

function CopyCode() {
  const [copied, flash] = useFlash();
  return (
    <button
      type="button"
      className="small-button with-icon copy-code"
      onClick={() => void api.copyCode().then(flash).catch(() => {})}
    >
      <IconSwap on={copied} first={<CopyIcon />} second={<Check size={13} />} />
      <Swap>{copied ? "Copied" : "Copy Code"}</Swap>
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

  // Rows that are here when the screen opens come in with the screen. Rows
  // that arrive later slide in on their own.
  const settled = useRef(false);
  useEffect(() => {
    settled.current = true;
  }, []);

  // A new copy: a ring goes out from the computer it came from.
  const newest = state.clips[0];
  const lastClip = useRef(newest?.id);
  const [ring, setRing] = useState<{ device: string; count: number } | null>(null);
  useEffect(() => {
    if (!newest || newest.id === lastClip.current) return;
    lastClip.current = newest.id;
    const from = state.devices.find((d) => (newest.mine ? d.me : !d.me && d.name === newest.origin));
    if (from) setRing((old) => ({ device: from.id, count: (old?.count ?? 0) + 1 }));
  }, [newest, state.devices]);

  return (
    <div className="live-body">
      <div className={state.devices.length > 3 ? "people many" : "people"}>
        {state.devices.map((device, index) => (
          <Person
            key={device.id}
            device={device}
            os={state.os}
            place={index}
            ring={ring?.device === device.id ? ring.count : 0}
          />
        ))}
      </div>

      <div className="group rise" style={turn(1)}>
        <div className="setting">
          <div className="setting-name">Session Code</div>
          <div className="setting-code">{state.code}</div>
          <button
            type="button"
            className="icon-button tiny"
            aria-label="Copy session code"
            onClick={() => void api.copyCode().then(flash).catch(() => {})}
          >
            <IconSwap on={copied} first={<CopyIcon />} second={<Check size={13} />} />
          </button>
        </div>
        <div className="divider flush" aria-hidden="true" />
        <div className="setting">
          <div className="setting-name">Share My Clipboard</div>
          <div className="setting-value">
            <Swap>{state.sharing ? "On" : "Paused"}</Swap>
          </div>
          <Switch on={state.sharing} label="Share my clipboard" onChange={(on) => void api.setSharing(on)} />
        </div>
      </div>

      <section className="section recent rise" style={turn(2)}>
        <h2 className="section-title">Recent</h2>
        <div className="group scroll">
          {state.clips.length === 0 ? (
            <div className="empty">
              <Swap>{others > 0 ? "Nothing copied yet." : "Waiting for the other computer to come back."}</Swap>
            </div>
          ) : (
            state.clips.map((clip, index) => (
              <ClipSlot key={clip.id} settled={settled}>
                {index > 0 && <div className="divider" aria-hidden="true" />}
                <ClipRow clip={clip} os={state.os} now={now} />
              </ClipSlot>
            ))
          )}
        </div>
      </section>

      <footer className="bar rise" style={turn(3)}>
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

/** One row in the list of copied things. A row that arrives after the screen
 *  is up slides in and lights up for a moment. */
function ClipSlot({ settled, children }: { settled: RefObject<boolean>; children: ReactNode }) {
  const [fresh] = useState(() => settled.current);
  return <div className={fresh ? "clip-slot fresh" : "clip-slot"}>{children}</div>;
}

function Person(props: { device: Device; os: Os; place: number; ring: number }) {
  const { device, os } = props;
  return (
    <div className={device.online ? "person" : "person away"} style={turn(props.place)}>
      <div className="avatar" aria-hidden="true">
        {props.ring > 0 && <span key={props.ring} className="ring" />}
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

function Switch(props: { on: boolean; label: string; onChange: (on: boolean) => void }) {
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
          <div key={clip.status} className={clip.status === "failed" ? "row-detail problem swap-block" : "row-detail swap-block"}>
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
      <Swap>{!hosting ? "Leave Session" : sure ? "End for Everyone?" : "End Session"}</Swap>
    </button>
  );
}

// -------------------------------------------------------------- allow ----

function AllowDialog({ request, closing }: { request: JoinRequest; closing: boolean }) {
  const allow = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    allow.current?.focus();
  }, []);
  return (
    <div className={closing ? "scrim closing" : "scrim"} inert={closing}>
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
