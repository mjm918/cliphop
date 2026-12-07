// Line icons, drawn to match the approved design.

import type { ClipIcon } from "./format";
import type { Os } from "./bridge";

const line = {
  fill: "none",
  stroke: "currentColor",
  strokeLinecap: "round",
  strokeLinejoin: "round",
} as const;

/** The ClipHop mark: two overlapping rounded squares. */
export function Mark({ size = 44, cover }: { size?: number; cover: string }) {
  return (
    <svg width={size} height={size} viewBox="0 0 44 44" {...line} strokeWidth={2.6} aria-hidden="true">
      <rect x="5" y="5" width="21" height="21" rx="6" />
      <rect className="mark-front" x="18" y="18" width="21" height="21" rx="6" fill={cover} />
    </svg>
  );
}

export function Lock() {
  return (
    <svg width="13" height="13" viewBox="0 0 14 14" {...line} strokeWidth={1.5} aria-hidden="true">
      <rect x="2.5" y="6" width="9" height="6.5" rx="1.8" />
      <path d="M4.5 6V4.2a2.5 2.5 0 0 1 5 0V6" />
    </svg>
  );
}

export function CopyIcon({ size = 14 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" {...line} strokeWidth={1.5} aria-hidden="true">
      <rect x="5.5" y="5.5" width="8" height="8" rx="2" />
      <path d="M3.5 10.5h-.3a1.2 1.2 0 0 1-1.2-1.2V3.2A1.2 1.2 0 0 1 3.2 2h6.1a1.2 1.2 0 0 1 1.2 1.2v.3" />
    </svg>
  );
}

export function Check({ size = 11 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 12 12" {...line} strokeWidth={1.8} aria-hidden="true">
      <path d="M2.5 6.5l2.5 2.5 4.5-5.5" />
    </svg>
  );
}

/** Three dots: the menu with the things that are not needed often. */
export function More() {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
      <circle cx="3" cy="8" r="1.4" />
      <circle cx="8" cy="8" r="1.4" />
      <circle cx="13" cy="8" r="1.4" />
    </svg>
  );
}

export function Back() {
  return (
    <svg width="14" height="14" viewBox="0 0 14 14" {...line} strokeWidth={1.8} aria-hidden="true">
      <path d="M8.5 3L4.5 7l4 4" />
    </svg>
  );
}

export function Arrive() {
  return (
    <svg width="14" height="14" viewBox="0 0 14 14" {...line} strokeWidth={1.6} aria-hidden="true">
      <path d="M7 2v7.5M4 6.8l3 3 3-3M2.5 12h9" />
    </svg>
  );
}

/** A laptop for Macs and Linux machines, a desktop screen for Windows ones. */
export function Computer({ os, size = 24, weight = 1.7 }: { os: Os; size?: number; weight?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" {...line} strokeWidth={weight} aria-hidden="true">
      {os === "windows" ? (
        <>
          <rect x="3" y="4" width="18" height="12" rx="2" />
          <path d="M9 20h6M12 16v4" />
        </>
      ) : (
        <>
          <rect x="4" y="5" width="16" height="11" rx="2" />
          <path d="M2 19h20" />
        </>
      )}
    </svg>
  );
}

export function ClipGlyph({ icon, size = 16 }: { icon: ClipIcon; size?: number }) {
  const common = { width: size, height: size, viewBox: "0 0 18 18", ...line, "aria-hidden": true } as const;
  switch (icon) {
    case "text":
      return (
        <svg {...common} strokeWidth={1.7}>
          <path d="M3 5h12M3 9h12M3 13h7" />
        </svg>
      );
    case "image":
      return (
        <svg {...common} strokeWidth={1.6}>
          <rect x="2.5" y="3.5" width="13" height="11" rx="2" />
          <circle cx="6.5" cy="7.5" r="1.2" />
          <path d="M3 13l3.5-3.5 2.5 2.5 2-2 4 4" />
        </svg>
      );
    case "folder":
      return (
        <svg {...common} strokeWidth={1.6}>
          <path d="M2.5 5.5A1.5 1.5 0 0 1 4 4h3l1.6 1.8H14a1.5 1.5 0 0 1 1.5 1.5v5.2A1.5 1.5 0 0 1 14 14H4a1.5 1.5 0 0 1-1.5-1.5v-7z" />
        </svg>
      );
    case "video":
      return (
        <svg {...common} strokeWidth={1.6}>
          <rect x="2.5" y="4" width="13" height="10" rx="2" />
          <path d="M7.5 7l3.5 2-3.5 2V7z" />
        </svg>
      );
    default:
      return (
        <svg {...common} strokeWidth={1.6}>
          <path d="M10.5 2.5H5.5a1.5 1.5 0 0 0-1.5 1.5v10a1.5 1.5 0 0 0 1.5 1.5h7a1.5 1.5 0 0 0 1.5-1.5V6l-3.5-3.5z" />
          <path d="M10.5 2.5V6H14" />
        </svg>
      );
  }
}
