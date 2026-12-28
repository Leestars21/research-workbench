import type { SVGProps } from "react";

// Independently drawn semantic line icons, using only simple geometric strokes.
// Each icon uses the same 24-unit coordinate system and inherits text color.
const paths = {
  library: "M4.5 4.5H9V19.5H4.5Z M11 4.5H15.5V19.5H11Z M17.5 5.5L20.5 5 22 19 19 19.5Z",
  search: "M15.8 10.3A5.5 5.5 0 1 1 4.8 10.3A5.5 5.5 0 1 1 15.8 10.3 M14.5 14.5L20 20",
  discover: "M20 12A8 8 0 1 1 4 12A8 8 0 1 1 20 12 M15.7 8.2L13.6 13.6 8.2 15.7 10.4 10.4Z",
  folder: "M3.5 7V19H20.5V8.5H12L9.5 5.5H3.5Z",
  notes: "M5 3.5H14L19 8.5V20.5H5Z M14 3.5V8.5H19 M8 12H16 M8 15.5H16 M8 18.5H13",
  research: "M9 3.5H15 M10 3.5V10L5.2 17.5Q4.3 20 7 20H17Q19.7 20 18.8 17.5L14 10V3.5 M8 14.5H16 M10 17.7H11 M14 16.6H15",
  tasks: "M7 5H19V20H5V7Z M8.8 10.5L10.2 12 12.8 9.2 M14 12H16.5 M8.8 15.5L10.2 17 12.8 14.2 M14 17H16.5",
  settings: "M9.5 3.5H14.5L15.1 6 17.4 7.4 19.8 6.8 21 10.3 19.1 12 19.5 14.6 21 16.5 18.6 19.4 16.4 18.6 14.4 20 13.8 22H10.2L9.6 20 7.6 18.6 5.4 19.4 3 16.5 4.5 14.6 4.9 12 3 10.3 4.2 6.8 6.6 7.4 8.9 6Z M15.3 12.5A3.3 3.3 0 1 1 8.7 12.5A3.3 3.3 0 1 1 15.3 12.5",
  diagnostics: "M3 4H21V20H3Z M5.5 13H8.5L11 8 13.5 16 16 11H18.5",
  agent: "M6 8H18V18H6Z M12 8V4.7L14 3.5 M3.8 11V15 M20.2 11V15 M9 12H10 M14 12H15 M10 15.5H14",
  reading: "M3.5 5.5Q8 4.1 12 7V19Q8 16.5 3.5 18Z M20.5 5.5Q16 4.1 12 7V19Q16 16.5 20.5 18Z",
  graph: "M5 18L11 7 19 15 M11 7L19 15 M7.5 18A2.5 2.5 0 1 1 2.5 18A2.5 2.5 0 1 1 7.5 18 M13.5 7A2.5 2.5 0 1 1 8.5 7A2.5 2.5 0 1 1 13.5 7 M21.5 15A2.5 2.5 0 1 1 16.5 15A2.5 2.5 0 1 1 21.5 15",
  matrix: "M4 4H10V10H4Z M14 4H20V10H14Z M4 14H10V20H4Z M14 14H20V20H14Z",
  review: "M5 3.5H19V20.5H5Z M8 7.5H16 M8 11.5H16 M8 15.5L10.5 18 16.5 13",
  skills: "M12 3.5L15 8.5H21L18 13.5 21 18.5H15L12 22 9 18.5H3L6 13.5 3 8.5H9Z M9.5 13.5H14.5 M12 11V16",
  sparkles: "M12 3.5Q13 10 19.5 11Q13 12 12 18.5Q11 12 4.5 11Q11 10 12 3.5Z M19.5 3V7.5 M17.2 5.2H21.8 M5 16.5V21 M2.8 18.8H7.2",
  panel: "M3.5 4.5H20.5V19.5H3.5Z M9 4.5V19.5 M5.5 8H7 M5.5 11H7",
  panelRight: "M3.5 4.5H20.5V19.5H3.5Z M15 4.5V19.5 M17 8H18.5 M17 11H18.5",
  chevron: "M9.2 5.8L15.4 12 9.2 18.2",
  chevronDown: "M5.8 9.2L12 15.4 18.2 9.2",
  close: "M6.3 6.3L17.7 17.7 M17.7 6.3L6.3 17.7",
  plus: "M12 4.8V19.2 M4.8 12H19.2",
  refresh: "M19.5 9.2A7.9 7.9 0 0 0 6.1 6.2L4.6 8 M4.6 4.5V8.1H8.4 M4.5 14.8A7.9 7.9 0 0 0 17.9 17.8L19.4 16 M19.4 19.5V15.9H15.6",
  sun: "M15.8 12A3.8 3.8 0 1 1 8.2 12A3.8 3.8 0 1 1 15.8 12 M12 3V5.5 M12 18.5V21 M3 12H5.5 M18.5 12H21 M5.6 5.6L7.4 7.4 M16.6 16.6L18.4 18.4 M5.6 18.4L7.4 16.6 M16.6 7.4L18.4 5.6",
  moon: "M17.5 4.2Q9.6 3.5 6 10.2Q2.8 17.4 10.5 20.2Q17.3 22 20.1 15.2Q14 16 13.1 10.5Q12.6 6.9 17.5 4.2Z",
  command: "M4 6H20V18H4Z M7 9H9 M11 9H13 M15 9H17 M7 12H9 M11 12H13 M15 12H17 M8 15H16",
  file: "M5.5 3.5H14.5L19 8V20.5H5.5Z M14.5 3.5V8H19",
  arrowLeft: "M4.5 12H20 M4.5 12L11 5.5 M4.5 12L11 18.5",
  arrowRight: "M4 12H19.5 M19.5 12L13 5.5 M19.5 12L13 18.5",
  link: "M9.5 14.5L14.5 9.5 M8.4 11.2L6.5 13.1Q3.8 15.8 6.2 18.2Q8.7 20.7 11.4 18L13.3 16.1 M10.7 7.9L12.6 6Q15.3 3.3 17.8 5.8Q20.2 8.2 17.5 10.9L15.6 12.8",
  export: "M5 12V20H19V12 M12 15.5V3.5 M7.5 8L12 3.5 16.5 8",
  save: "M4.5 4.5H17L19.5 7V19.5H4.5Z M8 4.5V10H15V4.5 M8 19.5V14H16V19.5",
  check: "M5.5 12.5L10.2 17.2 19 7",
  warning: "M12 3.8L21 19.8H3Z M12 9V14 M12 17.2V17.6",
  info: "M20.4 12A8.4 8.4 0 1 1 3.6 12A8.4 8.4 0 1 1 20.4 12 M12 11V17 M12 7V7.5",
  play: "M8 5.5L18.5 12 8 18.5Z",
  stop: "M6 6H18V18H6Z",
  history: "M4 8.5L4 4.5 M4 8.5H8 M4.5 8A8 8 0 1 1 4.8 16 M12 7.5V12.5L15 14.5",
  trash: "M5 7H19 M9 7V4H15V7 M7 7L8 20H16L17 7 M10 10.5V16.5 M14 10.5V16.5",
  more: "M6.4 12A1.4 1.4 0 1 1 3.6 12A1.4 1.4 0 1 1 6.4 12 M13.4 12A1.4 1.4 0 1 1 10.6 12A1.4 1.4 0 1 1 13.4 12 M20.4 12A1.4 1.4 0 1 1 17.6 12A1.4 1.4 0 1 1 20.4 12",
} as const;

export type IconName = keyof typeof paths;

export function Icon({
  name,
  size = 18,
  ...props
}: SVGProps<SVGSVGElement> & { name: IconName; size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.6"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
      {...props}
    >
      <path d={paths[name]} />
    </svg>
  );
}
