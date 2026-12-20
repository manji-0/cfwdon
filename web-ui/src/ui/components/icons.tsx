import type { SVGProps } from "react";

type IconProps = SVGProps<SVGSVGElement>;

/** cfwdon brand mark: cloud edge with federated nodes. */
export const IconBrand = (props: IconProps) => (
  <svg viewBox="0 0 24 24" fill="none" aria-hidden="true" {...props}>
    <path
      d="M6.75 14.25h9.75a3.5 3.5 0 1 0-.78-6.94A4.75 4.75 0 0 0 6.1 6.55a3.5 3.5 0 0 0 .65 7.7Z"
      fill="currentColor"
    />
    <circle cx="8.75" cy="18.35" r="1.3" fill="currentColor" />
    <circle cx="12" cy="18.35" r="1.3" fill="currentColor" />
    <circle cx="15.25" cy="18.35" r="1.3" fill="currentColor" />
  </svg>
);

export const IconHome = (props: IconProps) => (
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" {...props}>
    <path d="M4 10.5 12 4l8 6.5V20a1 1 0 0 1-1 1h-5v-6H10v6H5a1 1 0 0 1-1-1v-9.5Z" />
  </svg>
);

export const IconBell = (props: IconProps) => (
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" {...props}>
    <path d="M18 16v-5a6 6 0 1 0-12 0v5l-2 2h16l-2-2Z" />
    <path d="M10 20a2 2 0 0 0 4 0" />
  </svg>
);

export const IconSearch = (props: IconProps) => (
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" {...props}>
    <circle cx="11" cy="11" r="6" />
    <path d="m20 20-3.5-3.5" />
  </svg>
);

export const IconUser = (props: IconProps) => (
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" {...props}>
    <circle cx="12" cy="8" r="4" />
    <path d="M5 20a7 7 0 0 1 14 0" />
  </svg>
);

export const IconPen = (props: IconProps) => (
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" {...props}>
    <path d="M12 20h9" />
    <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4 12.5-12.5Z" />
  </svg>
);


export const IconClose = (props: IconProps) => (
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" {...props}>
    <path d="M6 6l12 12M18 6 6 18" />
  </svg>
);

const strokeIcon = (props: IconProps) => ({
  viewBox: "0 0 24 24",
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.8,
  strokeLinecap: "round" as const,
  strokeLinejoin: "round" as const,
  "aria-hidden": true,
  ...props,
});

export const IconReply = (props: IconProps) => (
  <svg {...strokeIcon(props)}>
    <path d="M10 8 5 12.5 10 17" />
    <path d="M5.5 12.5H14a5 5 0 0 1 5 5V19" />
  </svg>
);

export const IconBoost = (props: IconProps) => (
  <svg {...strokeIcon(props)}>
    <path d="M17 3.5 20 6.5l-3 3" />
    <path d="M4 11.5v-1a4 4 0 0 1 4-4h12" />
    <path d="M7 20.5 4 17.5l3-3" />
    <path d="M20 12.5v1a4 4 0 0 1-4 4H4" />
  </svg>
);

/** Filled when `filled` is set, for an active favourite. */
export const IconHeart = ({ filled = false, ...props }: IconProps & { filled?: boolean }) => (
  <svg {...strokeIcon(props)} fill={filled ? "currentColor" : "none"}>
    <path d="M12 20s-7-4.35-7-10a4 4 0 0 1 7-2.65A4 4 0 0 1 19 10c0 5.65-7 10-7 10Z" />
  </svg>
);

/** Filled when `filled` is set, for a bookmarked status. */
export const IconBookmark = ({ filled = false, ...props }: IconProps & { filled?: boolean }) => (
  <svg {...strokeIcon(props)} fill={filled ? "currentColor" : "none"}>
    <path d="M6.5 4h11a1 1 0 0 1 1 1v15l-6.5-4.5L5.5 20V5a1 1 0 0 1 1-1Z" />
  </svg>
);

export const IconThread = (props: IconProps) => (
  <svg {...strokeIcon(props)}>
    <path d="M5 5.5h14M5 10.5h14M5 15.5h8" />
    <path d="M16 15l3 3-3 3" />
  </svg>
);

export const IconMore = (props: IconProps) => (
  <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true" {...props}>
    <circle cx="5.5" cy="12" r="1.6" />
    <circle cx="12" cy="12" r="1.6" />
    <circle cx="18.5" cy="12" r="1.6" />
  </svg>
);

export const IconImage = (props: IconProps) => (
  <svg {...strokeIcon(props)}>
    <rect x="3.5" y="4.5" width="17" height="15" rx="2" />
    <circle cx="9" cy="10" r="1.6" />
    <path d="m20.5 15.5-4.5-4.5-9 8.5" />
  </svg>
);

export const IconPoll = (props: IconProps) => (
  <svg {...strokeIcon(props)}>
    <path d="M5 6.5h9M5 12h14M5 17.5h6" />
  </svg>
);

export const IconWarning = (props: IconProps) => (
  <svg {...strokeIcon(props)}>
    <path d="M12 4 2.8 19.5h18.4L12 4Z" />
    <path d="M12 10v4" />
    <path d="M12 17h.01" />
  </svg>
);

export const IconSmile = (props: IconProps) => (
  <svg {...strokeIcon(props)}>
    <circle cx="12" cy="12" r="8.5" />
    <path d="M8.5 14a4 4 0 0 0 7 0" />
    <path d="M9.25 9.5h.01M14.75 9.5h.01" />
  </svg>
);

export const IconClock = (props: IconProps) => (
  <svg {...strokeIcon(props)}>
    <circle cx="12" cy="12" r="8.5" />
    <path d="M12 7.5V12l3 2" />
  </svg>
);
