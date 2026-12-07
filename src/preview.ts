// Stand-in for the Rust side, used only when a page is opened in a plain
// browser during design work (`pnpm dev`). It is left out of the real app.
//
// Pick what to look at with the address:
//   ?view=main&screen=welcome|join|joining|host|allow|live|empty
//   ?view=hud        add &os=windows or &os=linux, &still

import type { AppState, Clip, Device, View } from "./bridge";

const params = new URLSearchParams(location.search);
export const os = params.get("os") ?? "macos";
const screen = params.get("screen") ?? "welcome";

/** Open straight on the code entry screen. */
export const startOnJoin = screen === "join";
// `&still` turns motion off, for clean pictures.
if (params.has("still")) document.documentElement.dataset.still = "1";

export function view(): View {
  return params.get("view") === "hud" ? "hud" : "main";
}

const me: Device = { id: "a", name: "MacBook Pro", os, online: true, host: true, me: true };
const office: Device = { id: "b", name: "Office-PC", os: "windows", online: true, host: false, me: false };
const thinkpad: Device = { id: "c", name: "ThinkPad", os: "linux", online: true, host: false, me: false };

const now = Date.now();
function clip(part: Partial<Clip>): Clip {
  return {
    id: Math.random().toString(36).slice(2),
    kind: "text",
    title: "",
    size: 0,
    width: 0,
    height: 0,
    count: 0,
    folder: false,
    origin: "Office-PC",
    mine: false,
    ts: now,
    status: "ready",
    done: 0,
    total: 0,
    on_clipboard: false,
    ...part,
  };
}

const clips: Clip[] = [
  clip({ title: "Total is RM 4,280.00, due 15 Dec", on_clipboard: true }),
  clip({ kind: "image", title: "Image", size: 1_200_000, width: 1920, height: 1080, origin: "ThinkPad", ts: now - 120_000 }),
  clip({ kind: "files", title: "Q4-report.pdf", size: 4_800_000, count: 1, origin: "MacBook Pro", mine: true, status: "sent", ts: now - 300_000 }),
  clip({ kind: "files", title: "holiday-video.mp4", size: 2_300_000_000, count: 1, status: "receiving", done: 1_500_000_000, total: 2_300_000_000, ts: now - 400_000 }),
];

const base: AppState = {
  phase: "idle",
  hosting: false,
  code: null,
  name: "MacBook Pro",
  os,
  devices: [],
  requests: [],
  clips: [],
  sharing: true,
  notice: null,
};

const hosting: AppState = { ...base, phase: "hosting", hosting: true, code: "4829 1375 6021", devices: [me] };
const live: AppState = { ...hosting, devices: [me, office, thinkpad], clips };

const screens: Record<string, AppState> = {
  welcome: base,
  join: base,
  joining: { ...base, phase: "pending", code: "4829 1375 6021" },
  host: hosting,
  allow: { ...hosting, requests: [{ id: "b", name: "Office-PC", os: "windows" }] },
  live,
  empty: { ...hosting, devices: [me, office] },
};

let state: AppState = view() === "main" ? (screens[screen] ?? base) : live;
const listeners = new Set<(state: AppState) => void>();

function set(next: AppState) {
  state = next;
  listeners.forEach((listener) => listener(state));
}

// Design work: change the made-up state from the browser console, to watch
// the motion that goes with it. For example `demo.copy()`.
Object.assign(window, {
  demo: {
    /** Something new is copied, here (`true`) or on another computer. */
    copy: (mine = false) =>
      set({
        ...state,
        clips: [
          clip({
            title: mine ? "Meeting moved to 3 pm" : "https://example.com/invoice/2041",
            origin: mine ? "MacBook Pro" : "Office-PC",
            mine,
            status: mine ? "sent" : "ready",
            ts: Date.now(),
            on_clipboard: true,
          }),
          ...state.clips.map((old) => ({ ...old, on_clipboard: false })),
        ],
      }),
    /** Another computer asks to join. */
    ask: () => set({ ...state, requests: [{ id: "b", name: "Office-PC", os: "windows" }] }),
    /** The last computer in the list goes offline, or comes back. */
    away: (gone = true) =>
      set({ ...state, devices: state.devices.map((d, i, all) => (i === all.length - 1 ? { ...d, online: !gone } : d)) }),
  },
});

export function onState(handler: (state: AppState) => void): () => void {
  listeners.add(handler);
  return () => void listeners.delete(handler);
}

export function onHud(handler: (text: string) => void): () => void {
  let on = true;
  void Promise.resolve().then(() => on && handler("Copied from Office-PC"));
  return () => {
    on = false;
  };
}

export async function call(command: string, args?: Record<string, unknown>): Promise<unknown> {
  switch (command) {
    case "get_state":
      return state;
    case "start_session":
      set({ ...base, phase: "starting" });
      setTimeout(() => set(hosting), 900);
      return;
    case "join_session":
      set({ ...base, phase: "connecting", code: "4829 1375 6021" });
      setTimeout(() => set({ ...base, notice: "No session found for that code. Check the code, and that the other computer is on." }), 1800);
      return;
    case "end_session":
      set(base);
      return;
    case "answer_join":
      set(args?.allow ? { ...live, devices: [me, office], clips: [] } : hosting);
      return;
    case "set_sharing":
      set({ ...state, sharing: Boolean(args?.on) });
      return;
    case "clear_notice":
      set({ ...state, notice: null });
      return;
    default:
      return;
  }
}
