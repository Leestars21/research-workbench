/** Saved modes keep workspace.theme identity; additional preferences use settings.appearance. */
export const appearanceSettingKey = "appearance";
export const appearancePresets = [
  {
    id: "light",
    scheme: "light",
    name: "清爽浅色",
    scene: "白天、文献检索和长时间阅读",
    summary: "冷静的白底与浅灰分区，文字清楚，边框很轻。",
    swatch: {
      background: "#f4f5f7",
      surface: "#ffffff",
      text: "#22252b",
      muted: "#535d6b",
      border: "#e3e6eb",
      accent: "#3d5f96",
      accentSoft: "#e9eff9",
    },
    surfaces: ["#f4f5f7", "#ffffff", "#f6f7f9", "#fafbfc"],
  },
  {
    id: "paper",
    scheme: "light",
    name: "暖调纸页",
    scene: "长时间精读、整理笔记，或觉得白底偏亮时",
    summary: "微暖的纸色底与柔和墨色，降低大面积白色的刺激。",
    swatch: {
      background: "#f3efe6",
      surface: "#fbf8f1",
      text: "#2b2824",
      muted: "#5a5348",
      border: "#e3dccd",
      accent: "#3b5f80",
      accentSoft: "#e4eaee",
    },
    surfaces: ["#f3efe6", "#fbf8f1", "#fffdf8", "#f5f1e8", "#f8f5ec"],
  },
  {
    id: "dark",
    scheme: "dark",
    name: "柔和深色",
    scene: "夜间或光线较暗的环境",
    summary: "深灰分区保留层次，PDF 页面保持原始颜色。",
    swatch: {
      background: "#1f2227",
      surface: "#25282e",
      text: "#d9dce2",
      muted: "#a9b0bc",
      border: "#353a43",
      accent: "#9db7e4",
      accentSoft: "#2c3a50",
    },
    surfaces: [
      "#1f2227",
      "#25282e",
      "#2c3037",
      "#212429",
      "#272a30",
      "#2a2e35",
    ],
  },
  {
    id: "black",
    scheme: "dark",
    name: "纯黑",
    scene: "偏好黑色背景的工作环境",
    summary: "黑色背景与分层深色容器，菜单和输入区域保持清晰。",
    swatch: {
      background: "#000000",
      surface: "#111317",
      text: "#e6e8ed",
      muted: "#adb5c3",
      border: "#303640",
      accent: "#9db7e4",
      accentSoft: "#202e44",
    },
    surfaces: [
      "#000000",
      "#111317",
      "#1b1e24",
      "#0b0d10",
      "#171a20",
      "#20242b",
    ],
  },
] as const;

export type ActualAppearanceId = (typeof appearancePresets)[number]["id"];
export type AppearanceId = ActualAppearanceId | "system";
export const defaultAppearance: AppearanceId = "light";
export const appearanceModes = [
  {
    id: "system",
    name: "跟随系统",
    summary: "随 Windows 的浅色、深色设置切换。",
  },
  ...appearancePresets,
] as const;
export type AppearanceConfig = {
  accentColor: string | null;
  density: "compact" | "comfortable" | "spacious";
  scale: number;
  motion: boolean;
  reducedMotion: boolean;
  translucency: boolean;
};
export const defaultAppearanceConfig: Readonly<AppearanceConfig> = {
  accentColor: null,
  density: "comfortable",
  scale: 1,
  motion: true,
  reducedMotion: false,
  translucency: false,
};
export const accentPresets = [
  { color: "#3d5f96", name: "蓝" },
  { color: "#287461", name: "青绿" },
  { color: "#7655a4", name: "紫" },
  { color: "#986239", name: "茶" },
  { color: "#a14e69", name: "玫红" },
  { color: "#596372", name: "石墨" },
] as const;

/** Unknown or missing saved values fall back to the default preset. */
export function parseAppearance(value: unknown): AppearanceId {
  return (
    appearanceModes.find((mode) => mode.id === value)?.id ?? defaultAppearance
  );
}

export function normalizeHex(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const match = /^#?([\da-f]{3}|[\da-f]{6})$/i.exec(value.trim());
  if (!match) return null;
  const color = match[1].toLowerCase();
  return (
    "#" +
    (color.length === 3
      ? [...color].map((part) => part + part).join("")
      : color)
  );
}

export function parseAppearanceConfig(value: unknown): AppearanceConfig {
  const row =
    value && typeof value === "object" && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : {};
  return {
    accentColor: normalizeHex(row.accentColor),
    density:
      row.density === "compact" || row.density === "spacious"
        ? row.density
        : "comfortable",
    scale:
      typeof row.scale === "number" && Number.isFinite(row.scale)
        ? Math.round(Math.max(0.85, Math.min(1.25, row.scale)) * 100) / 100
        : 1,
    motion: typeof row.motion === "boolean" ? row.motion : true,
    reducedMotion: row.reducedMotion === true,
    translucency: row.translucency === true,
  };
}

function systemDark(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-color-scheme: dark)").matches
  );
}

export function appearancePreset(value: unknown, prefersDark = systemDark()) {
  const mode = parseAppearance(value);
  const id = mode === "system" ? (prefersDark ? "dark" : "light") : mode;
  return appearancePresets.find((preset) => preset.id === id)!;
}

export function appearanceScheme(
  value: unknown,
  prefersDark = systemDark(),
): "light" | "dark" {
  return appearancePreset(value, prefersDark).scheme;
}

/**
 * The header shortcut switches between day and night. Returning from the dark preset
 * restores the light preset the user last chose rather than always the default one.
 */
export function toggleAppearance(
  current: unknown,
  lastLight: unknown,
): AppearanceId {
  if (appearanceScheme(current) === "dark") {
    const remembered = parseAppearance(lastLight);
    return appearanceScheme(remembered) === "light"
      ? remembered
      : defaultAppearance;
  }
  return "dark";
}

type Rgb = [number, number, number];
function rgb(color: string): Rgb {
  return [1, 3, 5].map((index) =>
    parseInt(color.slice(index, index + 2), 16),
  ) as Rgb;
}
function hex(channels: Rgb): string {
  return (
    "#" +
    channels
      .map((channel) => Math.round(channel).toString(16).padStart(2, "0"))
      .join("")
  );
}
function mix(first: string, second: string, amount: number): string {
  const start = rgb(first),
    end = rgb(second);
  return hex(
    start.map(
      (channel, index) => channel * (1 - amount) + end[index] * amount,
    ) as Rgb,
  );
}
function luminance(color: string): number {
  const channels = rgb(color).map((part) => {
    const channel = part / 255;
    return channel <= 0.04045
      ? channel / 12.92
      : ((channel + 0.055) / 1.055) ** 2.4;
  });
  return channels[0] * 0.2126 + channels[1] * 0.7152 + channels[2] * 0.0722;
}
export function contrastRatio(first: string, second: string): number {
  const a = normalizeHex(first),
    b = normalizeHex(second);
  if (!a || !b) return 0;
  const values = [luminance(a), luminance(b)].sort((one, two) => one - two);
  return (values[1] + 0.05) / (values[0] + 0.05);
}

/** Keep the selected hue while moving toward a readable brightness. */
function readableColor(
  seed: string,
  backgrounds: string[],
  dark: boolean,
  minimum: number,
): string {
  const end = dark ? "#ffffff" : "#000000";
  for (let step = 0; step <= 100; step++) {
    const candidate = mix(seed, end, step / 100);
    if (
      backgrounds.every(
        (background) => contrastRatio(candidate, background) >= minimum,
      )
    )
      return candidate;
  }
  return end;
}
const colorProperties = [
  "--accent",
  "--accent-text",
  "--accent-soft",
  "--primary",
  "--primary-hover",
  "--on-primary",
  "--focus",
  "--selection",
  "--active",
  "--hover",
];

/** Accent roles change with the seed; scientific and semantic status palettes remain fixed. */
export function appearanceVariables(
  mode: unknown,
  value: unknown = undefined,
  prefersDark = systemDark(),
): Record<string, string> {
  const config = parseAppearanceConfig(value),
    preset = appearancePreset(mode, prefersDark);
  const compact = config.density === "compact",
    spacious = config.density === "spacious";
  const spaces = compact
    ? [3, 6, 9, 12, 15, 18]
    : spacious
      ? [5, 10, 15, 20, 25, 30]
      : [4, 8, 12, 16, 20, 24];
  const variables: Record<string, string> = {
    "--ui-scale": String(config.scale),
    "--control-height": compact ? "28px" : spacious ? "38px" : "32px",
    "--row-padding-y": compact ? "5px" : spacious ? "11px" : "8px",
    "--motion-duration":
      config.motion && !config.reducedMotion ? "120ms" : "0ms",
  };
  spaces.forEach((space, index) => {
    variables[`--space-${index + 1}`] = `${space}px`;
  });
  if (!config.accentColor) return variables;
  const dark = preset.scheme === "dark",
    surface = preset.swatch.surface;
  const soft = mix(surface, config.accentColor, dark ? 0.18 : 0.1);
  const accent = readableColor(
    config.accentColor,
    [...preset.surfaces, soft],
    dark,
    4.5,
  );
  const primary = readableColor(
    config.accentColor,
    [...preset.surfaces],
    dark,
    3,
  );
  const onPrimary =
    contrastRatio(primary, "#ffffff") >= contrastRatio(primary, "#000000")
      ? "#ffffff"
      : "#000000";
  return {
    ...variables,
    "--accent": accent,
    "--accent-text": accent,
    "--accent-soft": soft,
    "--primary": primary,
    "--primary-hover": mix(
      primary,
      onPrimary === "#ffffff" ? "#000000" : "#ffffff",
      0.12,
    ),
    "--on-primary": onPrimary,
    "--focus": accent,
    "--selection": mix(surface, accent, dark ? 0.22 : 0.15),
    "--active": soft,
    "--hover": mix(surface, config.accentColor, dark ? 0.09 : 0.05),
  };
}

export type AppearanceTarget = {
  dataset: Record<string, string | undefined>;
  style?: {
    setProperty(name: string, value: string): void;
    removeProperty?(name: string): string;
  };
};
const applied = new WeakMap<
  AppearanceTarget,
  { mode: AppearanceId; config: AppearanceConfig }
>();

/** A system change reuses the last visible preview rather than a stale saved configuration. */
export function applyAppearance(
  target: AppearanceTarget,
  value: unknown,
  preferences: unknown = undefined,
  prefersDark = systemDark(),
): ActualAppearanceId {
  const mode = parseAppearance(value),
    config = parseAppearanceConfig(preferences),
    preset = appearancePreset(mode, prefersDark);
  applied.set(target, { mode, config });
  const attributes = {
    theme: preset.id,
    appearanceMode: mode,
    scheme: preset.scheme,
    density: config.density,
    motion: config.motion ? "on" : "off",
    reducedMotion: config.reducedMotion ? "true" : "false",
    translucency: config.translucency ? "true" : "false",
  };
  for (const [key, setting] of Object.entries(attributes))
    if (target.dataset[key] !== setting) target.dataset[key] = setting;
  for (const name of colorProperties) {
    if (target.style?.removeProperty) target.style.removeProperty(name);
    else target.style?.setProperty(name, "");
  }
  for (const [name, setting] of Object.entries(
    appearanceVariables(mode, config, prefersDark),
  ))
    target.style?.setProperty(name, setting);
  return preset.id;
}

export function reapplyAppearance(
  target: AppearanceTarget,
  prefersDark = systemDark(),
): ActualAppearanceId {
  const current = applied.get(target);
  return applyAppearance(
    target,
    current?.mode ?? target.dataset.appearanceMode ?? target.dataset.theme,
    current?.config,
    prefersDark,
  );
}

export function listenSystemAppearance(callback: () => void): () => void {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function")
    return () => {};
  const media = window.matchMedia("(prefers-color-scheme: dark)");
  media.addEventListener("change", callback);
  return () => media.removeEventListener("change", callback);
}

export function observeSystemAppearance(target: AppearanceTarget): () => void {
  return listenSystemAppearance(() => {
    if (applied.get(target)?.mode === "system") reapplyAppearance(target);
  });
}
