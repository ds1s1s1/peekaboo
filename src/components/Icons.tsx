interface IconProps {
  className?: string;
}

/** Pure geometric Optical Eclipse Shutter mark — zero religious symbols, crisp at 16px..64px. */
export function PeekabooMark({ className = "w-5 h-5" }: IconProps) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      className={className}
      aria-hidden="true"
    >
      <rect
        x="2"
        y="2"
        width="20"
        height="20"
        rx="6"
        fill="currentColor"
        fillOpacity="0.14"
        stroke="currentColor"
        strokeOpacity="0.28"
        strokeWidth="1.2"
      />
      <path
        fillRule="evenodd"
        clipRule="evenodd"
        d="M12 6.2a5.8 5.8 0 1 0 5.8 5.8A5.8 5.8 0 0 0 12 6.2Zm2.05 1.02a4.65 4.65 0 1 1-4.65 4.65 4.65 4.65 0 0 1 4.65-4.65Z"
        fill="currentColor"
      />
    </svg>
  );
}

export function EclipseIcon({ className = "w-4 h-4" }: IconProps) {
  return (
    <svg viewBox="0 0 20 20" fill="none" className={className} aria-hidden="true">
      <circle cx="10" cy="10" r="6.8" stroke="currentColor" strokeWidth="1.6" />
      <path
        d="M10 3.2A6.8 6.8 0 0 1 10 16.8V3.2Z"
        fill="currentColor"
      />
    </svg>
  );
}

export function SunBacklightIcon({ className = "w-4 h-4" }: IconProps) {
  return (
    <svg viewBox="0 0 20 20" fill="none" className={className} aria-hidden="true">
      <circle cx="10" cy="10" r="3.6" stroke="currentColor" strokeWidth="1.6" />
      <path
        d="M10 2.5v2M10 15.5v2M2.5 10h2M15.5 10h2M4.7 4.7l1.4 1.4M13.9 13.9l1.4 1.4M15.3 4.7l-1.4 1.4M6.1 13.9l-1.4 1.4"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
      />
    </svg>
  );
}

export function PowerIcon({ className = "w-4 h-4" }: IconProps) {
  return (
    <svg viewBox="0 0 20 20" fill="none" className={className} aria-hidden="true">
      <path
        d="M10 3.2v6.2M6.2 5.4a6.2 6.2 0 1 0 7.6 0"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
    </svg>
  );
}

export function LinkChainIcon({
  linked,
  className = "w-3.5 h-3.5",
}: IconProps & { linked: boolean }) {
  return linked ? (
    <svg viewBox="0 0 20 20" fill="none" className={className} aria-hidden="true">
      <path
        d="M8.4 11.6a3.5 3.5 0 0 0 4.95 0l2.1-2.1a3.5 3.5 0 0 0-4.95-4.95L9.3 5.75"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
      <path
        d="M11.6 8.4a3.5 3.5 0 0 0-4.95 0l-2.1 2.1a3.5 3.5 0 0 0 4.95 4.95l1.2-1.2"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
    </svg>
  ) : (
    <svg viewBox="0 0 20 20" fill="none" className={className} aria-hidden="true">
      <path
        d="M13.1 9.6l1.7-1.7a3.2 3.2 0 0 0-4.5-4.5L8.6 5.1M6.9 10.4l-1.7 1.7a3.2 3.2 0 0 0 4.5 4.5l1.7-1.7M4.5 4.5l11 11"
        stroke="currentColor"
        strokeWidth="1.7"
        strokeLinecap="round"
      />
    </svg>
  );
}

export function ChevronUpIcon({ className = "w-3.5 h-3.5" }: IconProps) {
  return (
    <svg viewBox="0 0 20 20" fill="none" className={className} aria-hidden="true">
      <path
        d="M5.5 12.2 10 7.7l4.5 4.5"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

export function GlassBarIcon({ className = "w-4 h-4" }: IconProps) {
  return (
    <svg viewBox="0 0 20 20" fill="none" className={className} aria-hidden="true">
      <rect
        x="2.5"
        y="6.2"
        width="15"
        height="7.6"
        rx="3.8"
        stroke="currentColor"
        strokeWidth="1.5"
      />
      <circle cx="6.2" cy="10" r="1.4" fill="currentColor" />
      <path
        d="M9.6 10h4.6"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
      />
    </svg>
  );
}

export function RefreshIcon({ className = "w-3.5 h-3.5" }: IconProps) {
  return (
    <svg viewBox="0 0 20 20" fill="none" className={className} aria-hidden="true">
      <path
        d="M16 10a6 6 0 1 1-1.5-3.95M16 4v3.2h-3.2"
        stroke="currentColor"
        strokeWidth="1.6"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

export function MonitorIcon({ className = "w-3.5 h-3.5" }: IconProps) {
  return (
    <svg viewBox="0 0 20 20" fill="none" className={className} aria-hidden="true">
      <rect
        x="2.5"
        y="3.5"
        width="15"
        height="10.2"
        rx="2"
        stroke="currentColor"
        strokeWidth="1.5"
      />
      <path
        d="M7.2 16.5h5.6M10 13.7v2.8"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
      />
    </svg>
  );
}

export function GripDotsIcon({ className = "w-3 h-3" }: IconProps) {
  return (
    <svg viewBox="0 0 12 16" fill="currentColor" className={className} aria-hidden="true">
      <circle cx="4" cy="4.5" r="1.15" />
      <circle cx="8" cy="4.5" r="1.15" />
      <circle cx="4" cy="8" r="1.15" />
      <circle cx="8" cy="8" r="1.15" />
      <circle cx="4" cy="11.5" r="1.15" />
      <circle cx="8" cy="11.5" r="1.15" />
    </svg>
  );
}
