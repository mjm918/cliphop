import type { Clip, Os } from "./bridge";

/** "4.8 MB". Counts in thousands, the way Finder does. */
export function bytes(n: number): string {
  if (n < 1000) return `${n} bytes`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = n / 1000;
  let unit = 0;
  while (value >= 1000 && unit < units.length - 1) {
    value /= 1000;
    unit += 1;
  }
  const text = value >= 100 || unit === 0 ? Math.round(value).toString() : value.toFixed(1);
  return `${text} ${units[unit]}`;
}

/** "1.5 of 2.3 GB" */
export function progress(done: number, total: number): string {
  const whole = bytes(total);
  const unit = whole.split(" ")[1];
  const scale = { bytes: 1, KB: 1e3, MB: 1e6, GB: 1e9, TB: 1e12 }[unit] ?? 1;
  const part = done / scale;
  const text = scale === 1 || part >= 100 ? Math.round(part).toString() : part.toFixed(1);
  return `${text} of ${whole}`;
}

export function percent(done: number, total: number): number {
  if (total <= 0) return 0;
  return Math.max(0, Math.min(100, Math.round((done / total) * 100)));
}

/** "just now", "2 min ago", "3 hr ago" */
export function ago(ts: number, now: number): string {
  const seconds = Math.max(0, Math.round((now - ts) / 1000));
  if (seconds < 45) return "just now";
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours} hr ago`;
  const days = Math.round(hours / 24);
  return `${days} d ago`;
}

/** What to call the computer the app is running on. */
export function thisComputer(os: Os): string {
  if (os === "macos") return "This Mac";
  if (os === "windows") return "This PC";
  return "This computer";
}

/** The same, for the middle of a sentence. */
export function thisComputerInline(os: Os): string {
  if (os === "macos") return "this Mac";
  if (os === "windows") return "this PC";
  return "this computer";
}

export function osName(os: Os): string {
  if (os === "macos") return "Mac";
  if (os === "windows") return "Windows";
  if (os === "linux") return "Linux";
  return "Computer";
}

export function pasteKey(os: Os): string {
  return os === "macos" ? "⌘V" : "Ctrl+V";
}

const VIDEO = /\.(mp4|mov|m4v|mkv|avi|webm)$/i;

export type ClipIcon = "text" | "image" | "file" | "folder" | "video";

export function clipIcon(clip: Clip): ClipIcon {
  if (clip.kind === "text") return "text";
  if (clip.kind === "image") return "image";
  if (clip.folder) return "folder";
  if (clip.count === 1 && VIDEO.test(clip.title)) return "video";
  return "file";
}

/** True while bytes are still moving. */
export function moving(clip: Clip): boolean {
  return (clip.status === "sending" || clip.status === "receiving") && clip.total > 0;
}

/** The small grey line under a clip's title. */
export function clipDetail(clip: Clip, os: Os, now: number, short = false): string {
  const parts: string[] = [];
  if (!short) {
    if (clip.kind === "image") {
      parts.push("Image");
      if (clip.width > 0) parts.push(`${clip.width} × ${clip.height}`);
    } else if (clip.kind === "files") {
      parts.push(clip.folder ? "Folder" : clip.count > 1 ? "Files" : "File");
    }
    if (clip.kind !== "text" && clip.size > 0) parts.push(bytes(clip.size));
  }
  parts.push(clip.mine ? thisComputer(os) : clip.origin);
  parts.push(ago(clip.ts, now));
  return parts.join(" · ");
}
