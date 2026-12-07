// The link between the pages and the Rust side of the app.
//
// When a page is opened in a plain browser (during design work, with
// `pnpm dev`), there is no Rust side, so a small stand-in answers instead.

import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

export type Phase =
  | "idle"
  | "starting"
  | "hosting"
  | "connecting"
  | "pending"
  | "joined"
  | "reconnecting";

export type Os = "macos" | "windows" | "linux" | string;

export interface Device {
  id: string;
  name: string;
  os: Os;
  online: boolean;
  host: boolean;
  me: boolean;
}

export interface JoinRequest {
  id: string;
  name: string;
  os: Os;
}

export type ClipKind = "text" | "image" | "files";
export type ClipStatus = "sending" | "sent" | "receiving" | "ready" | "failed" | "confirm";

export interface Clip {
  id: string;
  kind: ClipKind;
  title: string;
  size: number;
  width: number;
  height: number;
  count: number;
  folder: boolean;
  origin: string;
  mine: boolean;
  ts: number;
  status: ClipStatus;
  done: number;
  total: number;
  on_clipboard: boolean;
}

export interface AppState {
  phase: Phase;
  hosting: boolean;
  code: string | null;
  name: string;
  os: Os;
  devices: Device[];
  requests: JoinRequest[];
  clips: Clip[];
  sharing: boolean;
  notice: string | null;
}

export type View = "main" | "hud";

const inApp = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
const preview = import.meta.env.DEV && !inApp ? await import("./preview") : null;

/** Which window this page is running in. */
export function currentView(): View {
  if (preview) return preview.view();
  const label = inApp ? getCurrentWindow().label : "main";
  return label === "hud" ? "hud" : "main";
}

/** A first guess at the system, used until the app says for sure. */
export function guessOs(): Os {
  if (preview) return preview.os;
  const agent = navigator.userAgent;
  if (/Mac/i.test(agent)) return "macos";
  if (/Windows/i.test(agent)) return "windows";
  return "linux";
}

/** True when the page is open in a plain browser for design work. */
export const isPreview = preview !== null;

/** Design work only: open on the code entry screen. */
export const startOnJoin = preview?.startOnJoin ?? false;

export const emptyState: AppState = {
  phase: "idle",
  hosting: false,
  code: null,
  name: "",
  os: guessOs(),
  devices: [],
  requests: [],
  clips: [],
  sharing: true,
  notice: null,
};

function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (preview) return preview.call(command, args) as Promise<T>;
  return invoke<T>(command, args);
}

export const api = {
  getState: () => call<AppState>("get_state"),
  start: () => call<void>("start_session"),
  join: (code: string) => call<void>("join_session", { code }),
  end: () => call<void>("end_session"),
  answerJoin: (id: string, allow: boolean) => call<void>("answer_join", { id, allow }),
  setSharing: (on: boolean) => call<void>("set_sharing", { on }),
  clearNotice: () => call<void>("clear_notice"),
  copyCode: () => call<void>("copy_code"),
  sendWaiting: (id: string) => call<void>("send_waiting", { id }),
  /** Puts the app's screen away. The session keeps going. */
  hideMain: () => call<void>("hide_main"),
  quit: () => call<void>("quit_app"),
};

/** The app's version, like "0.1.0". */
export function appVersion(): Promise<string> {
  return inApp ? getVersion() : Promise.resolve("0.1.0");
}

/** Calls `handler` with every new state. Returns a function that stops it. */
export function onState(handler: (state: AppState) => void): () => void {
  if (preview) return preview.onState(handler);
  const stop = listen<AppState>("state", (event) => handler(event.payload));
  return () => void stop.then((off) => off());
}

/** Calls `handler` when the paste hint should show. */
export function onHud(handler: (text: string) => void): () => void {
  if (preview) return preview.onHud(handler);
  const stop = listen<{ text: string }>("hud", (event) => handler(event.payload.text));
  return () => void stop.then((off) => off());
}

/** Calls `handler` when the app asks for the code entry screen. */
export function onOpenJoin(handler: () => void): () => void {
  if (preview) return () => {};
  const stop = listen("open-join", () => handler());
  return () => void stop.then((off) => off());
}

/** Calls `handler` every time the tray panel opens. */
export function onPanelOpen(handler: () => void): () => void {
  if (preview) return () => {};
  const stop = listen("panel-open", () => handler());
  return () => void stop.then((off) => off());
}

/** The window buttons drawn by the page on Linux. */
export const windowControls = {
  close: () => (inApp ? getCurrentWindow().close() : Promise.resolve()),
  minimize: () => (inApp ? getCurrentWindow().minimize() : Promise.resolve()),
};
