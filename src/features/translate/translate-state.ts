// Pure logic of selection translation: settings, result and failure wording, text that is
// copied or saved, and the keyboard shortcut. No React, no Tauri: tests import this file.
import type { Row } from "../../shared/api.ts";
import type { GenerationAudit, SourceSnapshot } from "../../shared/contracts.ts";

/* ---------------------------------------------------------------------------- settings */

export type TranslateLanguage = "auto" | "en" | "zh";
export type TranslateSettings = {
  /** Selection translation in the reader. Off hides the action and the shortcut. */
  enabled: boolean;
  /** Floating window next to the selection (true) or a panel docked at the bottom. */
  popup: boolean;
  /** Translate as soon as text is selected. Spends the quota of the default service. */
  auto: boolean;
  provider: string;
  /** Tried once when the default service fails; "" for none. */
  fallback: string;
  dictionary: boolean;
  dictionaryProvider: string;
  source: TranslateLanguage;
  target: TranslateLanguage;
  fontSize: number;
  /** "" switches the shortcut off. */
  shortcut: string;
  cache: boolean;
  cacheLimit: number;
  /** Terms the user wants translated one way, whatever a service would choose. */
  glossary: GlossaryEntry[];
};
/** An English term and its Chinese name; used in both directions. */
export type GlossaryEntry = { en: string; zh: string };
export type SettingValue = string | number | boolean | GlossaryEntry[];

/** Setting keys in the workspace database. Core reads the ones it needs by these names. */
export const translateSettingKey: Record<keyof TranslateSettings, string> = {
  enabled: "translateEnabled",
  popup: "translatePopup",
  auto: "translateAuto",
  provider: "translateProvider",
  fallback: "translateFallback",
  dictionary: "translateDictionary",
  dictionaryProvider: "translateDictionaryProvider",
  source: "translateSource",
  target: "translateTarget",
  fontSize: "translateFontSize",
  shortcut: "translateShortcut",
  cache: "translateCache",
  cacheLimit: "translateCacheLimit",
  glossary: "translateGlossary",
};

export const TRANSLATE_FONT_SIZE = { min: 12, max: 20, fallback: 14 };
export const TRANSLATE_CACHE_LIMIT = { min: 50, max: 5000, fallback: 500 };
export const DEFAULT_TRANSLATE_SHORTCUT = "Ctrl+T";
/** Longer selections are not sent automatically; the user starts them. */
export const AUTO_TRANSLATE_MAX_CHARS = 1500;
/** As many entries, and terms as long, as Core reads. */
export const GLOSSARY_LIMIT = 300;
export const GLOSSARY_TERM_CHARS = 80;

function bounded(
  value: unknown,
  range: { min: number; max: number; fallback: number },
) {
  const number = typeof value === "number" ? value : Number.NaN;
  return Number.isFinite(number)
    ? Math.max(range.min, Math.min(range.max, Math.round(number)))
    : range.fallback;
}

/** Translation settings out of the workspace settings, with defaults for what is unset. */
export function translateSettings(raw?: Row | null): TranslateSettings {
  const value = raw || {};
  const flag = (key: string, fallback: boolean) =>
    typeof value[key] === "boolean" ? (value[key] as boolean) : fallback;
  const word = (key: string, fallback: string) =>
    typeof value[key] === "string" && value[key].trim()
      ? (value[key].trim() as string)
      : fallback;
  const language = (key: string): TranslateLanguage =>
    value[key] === "en" || value[key] === "zh" ? value[key] : "auto";
  return {
    enabled: flag("translateEnabled", true),
    popup: flag("translatePopup", true),
    auto: flag("translateAuto", false),
    provider: word("translateProvider", "mymemory"),
    fallback: word("translateFallback", ""),
    dictionary: flag("translateDictionary", true),
    dictionaryProvider: word("translateDictionaryProvider", "free-dictionary"),
    source: language("translateSource"),
    target: language("translateTarget"),
    fontSize: bounded(value.translateFontSize, TRANSLATE_FONT_SIZE),
    shortcut:
      value.translateShortcut === ""
        ? ""
        : normalizeShortcut(value.translateShortcut) ||
          DEFAULT_TRANSLATE_SHORTCUT,
    cache: flag("translateCache", true),
    cacheLimit: bounded(value.translateCacheLimit, TRANSLATE_CACHE_LIMIT),
    glossary: glossaryEntries(value.translateGlossary),
  };
}

/** The value that is stored for a field, brought into its valid range. */
export function storedSettingValue<K extends keyof TranslateSettings>(
  field: K,
  value: TranslateSettings[K],
): { key: string; value: SettingValue } {
  const key = translateSettingKey[field];
  if (field === "glossary") return { key, value: glossaryEntries(value) };
  if (field === "fontSize")
    return { key, value: bounded(value, TRANSLATE_FONT_SIZE) };
  if (field === "cacheLimit")
    return { key, value: bounded(value, TRANSLATE_CACHE_LIMIT) };
  if (field === "shortcut")
    return { key, value: value === "" ? "" : normalizeShortcut(value) };
  if (field === "source" || field === "target")
    return { key, value: value === "en" || value === "zh" ? value : "auto" };
  if (typeof value === "boolean") return { key, value };
  return { key, value: String(value ?? "").trim() };
}

/* ---------------------------------------------------------------------------- glossary */

/**
 * Greek letters, math symbols and TeX delimiters: Core replaces them by formula
 * placeholders before it applies the glossary (`mathy` in translate.rs), so a term that
 * contains one can never match.
 */
const FORMULA_CHARACTERS =
  /[\u0370-\u03ff\u2200-\u22ff\u{1d400}-\u{1d7ff}±×÷$\\]/u;
function usableTerm(term: string) {
  return (
    term.length > 0 &&
    [...term].length <= GLOSSARY_TERM_CHARS &&
    !/[\r\n]/.test(term) &&
    !/qzx/i.test(term) &&
    !FORMULA_CHARACTERS.test(term)
  );
}
/** The entries of a stored glossary that Core will use, in their order, without repeats. */
export function glossaryEntries(stored: unknown): GlossaryEntry[] {
  if (!Array.isArray(stored)) return [];
  const seen = new Set<string>();
  const entries: GlossaryEntry[] = [];
  for (const item of stored) {
    const en = typeof item?.en === "string" ? item.en.trim() : "";
    const zh = typeof item?.zh === "string" ? item.zh.trim() : "";
    const key = en.toLowerCase();
    if (!usableTerm(en) || !usableTerm(zh) || seen.has(key)) continue;
    seen.add(key);
    entries.push({ en, zh });
    if (entries.length >= GLOSSARY_LIMIT) break;
  }
  return entries;
}
/** A glossary as the user edits it: one `english term = 中文译名` per line. */
export function glossaryText(entries: GlossaryEntry[]): string {
  return entries.map((entry) => `${entry.en} = ${entry.zh}`).join("\n");
}
/**
 * Reads the edited glossary. Empty lines and lines starting with `#` are skipped; every
 * other line that cannot be used is reported with its number and never silently dropped.
 */
export function parseGlossary(text: string): {
  entries: GlossaryEntry[];
  problems: string[];
} {
  const entries: GlossaryEntry[] = [];
  const problems: string[] = [];
  const lines = new Map<string, number>();
  text.split(/\r?\n/).forEach((raw, index) => {
    const line = raw.trim(),
      number = index + 1;
    if (!line || line.startsWith("#")) return;
    const match = line.match(/^(.*?)\s*(?:=>|→|=|＝|\t)\s*(.*)$/);
    if (!match) {
      problems.push(`第 ${number} 行缺少“=”：${line}`);
      return;
    }
    const en = match[1].trim(),
      zh = match[2].trim();
    if (!en || !zh) {
      problems.push(`第 ${number} 行的术语或译名为空：${line}`);
      return;
    }
    if (FORMULA_CHARACTERS.test(en) || FORMULA_CHARACTERS.test(zh)) {
      problems.push(
        `第 ${number} 行含有希腊字母、数学符号或公式定界符（如 γ、≤、$）：这些字符在翻译前按公式保护，术语无法匹配。请改用不含这些字符的写法：${line}`,
      );
      return;
    }
    if (!usableTerm(en) || !usableTerm(zh)) {
      problems.push(
        `第 ${number} 行的术语或译名超过 ${GLOSSARY_TERM_CHARS} 个字符，或含有不能使用的内容：${line}`,
      );
      return;
    }
    if (!/[a-z]/i.test(en) || !/[\u3400-\u9fff]/.test(zh)) {
      problems.push(
        `第 ${number} 行应为“英文术语 = 中文译名”（左边英文，右边中文）：${line}`,
      );
      return;
    }
    const earlier = lines.get(en.toLowerCase());
    if (earlier) {
      problems.push(`第 ${number} 行与第 ${earlier} 行是同一个术语：${en}`);
      return;
    }
    if (entries.length >= GLOSSARY_LIMIT) {
      problems.push(`术语表最多 ${GLOSSARY_LIMIT} 条，第 ${number} 行未保存。`);
      return;
    }
    lines.set(en.toLowerCase(), number);
    entries.push({ en, zh });
  });
  return { entries, problems };
}

export const languageNames: Record<TranslateLanguage, string> = {
  auto: "自动",
  en: "英文",
  zh: "简体中文",
};

/** What a selection of this length does when "translate on selection" is on. */
export function autoTranslateDecision(
  settings: TranslateSettings,
  text: string,
): "translate" | "too-long" | "off" {
  if (!settings.enabled || !settings.auto || !text.trim()) return "off";
  return text.trim().length > AUTO_TRANSLATE_MAX_CHARS
    ? "too-long"
    : "translate";
}

/* --------------------------------------------------------------------------- providers */

export type ProviderOption = {
  id: string;
  name: string;
  type: string;
  ready: boolean;
  /** What is missing before the service can be used, in the user's words. */
  missing: string[];
  costNote: string;
  keyRequired: boolean;
  builtin: boolean;
};

/** Services of one capability out of `providers.list`, in the order Core lists them. */
export function providerOptions(
  listing: Row | undefined | null,
  capability: "translate" | "dictionary",
): ProviderOption[] {
  const items: Row[] = Array.isArray(listing?.items) ? listing.items : [];
  return items
    .filter(
      (item) =>
        item &&
        typeof item.id === "string" &&
        Array.isArray(item.capabilities) &&
        item.capabilities.includes(capability),
    )
    .map((item) => ({
      id: item.id,
      name: providerName(item),
      type: String(item.type || ""),
      ready: item.ready === true,
      missing: Array.isArray(item.missing) ? item.missing.map(String) : [],
      costNote: String(item.costNote || ""),
      keyRequired: item.keyRequired === true,
      builtin: item.builtin === true,
    }));
}
export function providerName(provider: Row | undefined | null): string {
  const name = typeof provider?.name === "string" ? provider.name.trim() : "";
  return name || String(provider?.id || "未命名服务");
}
export function providerStatus(option: ProviderOption): string {
  if (option.ready) return option.keyRequired ? "已配置" : "无需配置";
  return option.missing.length
    ? "未就绪：缺少" + option.missing.join("、")
    : "未就绪";
}

/* ----------------------------------------------------------------------------- results */

export type DictionaryView = {
  word: string;
  phonetic: string;
  meanings: {
    partOfSpeech: string;
    /** Chinese name of the part of speech followed by the original, e.g. "形容词 adjective". */
    label: string;
    definitions: { definition: string; example: string }[];
  }[];
  attribution: {
    /** Full credit line, as it is shown and saved with the entry. */
    text: string;
    source: string;
    sourceUrl: string;
    license: string;
    licenseUrl: string;
  };
  cached: boolean;
};
export type ResultView = {
  status: "completed" | "partial";
  /** "" when only a dictionary entry is available. */
  translated: string;
  segments: { text: string; translated: string }[];
  /** For example "英文 → 简体中文". */
  direction: string;
  providerId: string;
  providerName: string;
  cached: boolean;
  fallbackUsed: boolean;
  formulasProtected: number;
  /** Places where a glossary term decided the wording. */
  glossaryApplied: number;
  /** Warnings in the user's words: a failed default service, a failed dictionary lookup. */
  notes: string[];
  dictionary?: DictionaryView;
  /** A single word was looked up and the dictionary has no entry for it. */
  dictionaryMissing: boolean;
  generation?: GenerationAudit;
  sourceSnapshot?: SourceSnapshot;
};

const partsOfSpeech: Record<string, string> = {
  noun: "名词",
  "proper noun": "专有名词",
  verb: "动词",
  adjective: "形容词",
  adverb: "副词",
  pronoun: "代词",
  preposition: "介词",
  conjunction: "连词",
  interjection: "感叹词",
  determiner: "限定词",
  article: "冠词",
  numeral: "数词",
  abbreviation: "缩写",
  prefix: "前缀",
  suffix: "后缀",
  phrase: "短语",
};
export function partOfSpeechLabel(value: unknown): string {
  const original = typeof value === "string" ? value.trim() : "";
  const known = partsOfSpeech[original.toLowerCase()];
  return known ? `${known} ${original}` : original || "词性未注明";
}

function httpUrl(value: unknown): string {
  return typeof value === "string" && /^https?:\/\/\S+$/i.test(value.trim())
    ? value.trim()
    : "";
}
function hostName(url: string): string {
  const host = url.replace(/^https?:\/\//i, "").split(/[/?#]/)[0];
  return /(^|\.)wiktionary\.org$/i.test(host) ? "Wiktionary" : host;
}

/** A dictionary entry as it is shown. `undefined` unless the word was found. */
export function dictionaryView(
  dictionary: unknown,
): DictionaryView | undefined {
  const entry = dictionary as Row | null | undefined;
  if (!entry || entry.found !== true || !Array.isArray(entry.meanings)) return;
  const meanings = (entry.meanings as Row[])
    .map((meaning) => ({
      partOfSpeech: String(meaning?.partOfSpeech || ""),
      label: partOfSpeechLabel(meaning?.partOfSpeech),
      definitions: (Array.isArray(meaning?.definitions)
        ? (meaning.definitions as Row[])
        : []
      )
        .map((definition) => ({
          definition: String(definition?.definition || "").trim(),
          example: String(definition?.example || "").trim(),
        }))
        .filter((definition) => definition.definition),
    }))
    .filter((meaning) => meaning.definitions.length);
  if (!meanings.length) return;
  const attribution = (entry.attribution || {}) as Row;
  const sourceUrl = httpUrl(
    Array.isArray(attribution.sourceUrls) ? attribution.sourceUrls[0] : "",
  );
  const license = String(attribution.license || "").trim() || "CC BY-SA";
  const source = sourceUrl ? hostName(sourceUrl) : "Wiktionary";
  const service = String(entry.provider || "").trim();
  return {
    word: String(entry.word || "").trim(),
    phonetic: String(entry.phonetic || "").trim(),
    meanings,
    attribution: {
      // CC BY-SA asks for the source, the licence and a note that the text was shortened.
      text: `释义来自 ${source}${service ? `（经 ${service} 获取）` : ""}，按 ${license} 许可使用；此处为节选。`,
      source,
      sourceUrl,
      license,
      licenseUrl: httpUrl(attribution.licenseUrl),
    },
    cached: entry.cached === true,
  };
}

function warningText(warning: Row): string {
  const message = String(warning?.message || "").trim();
  switch (warning?.code) {
    case "primary-failed":
      // Core's message names the service that failed.
      return `默认服务未能翻译（${message || "原因未知"}），已改用备用服务。`;
    case "dictionary-failed":
      return `词典查询失败：${message || "原因未知"}`;
    case "translation-failed":
      return `未能取得译文：${message || "原因未知"}`;
    default:
      return message;
  }
}

/** What a finished `translate.run` shows (`status` completed or partial). */
export function resultView(result: Row): ResultView {
  const translated =
    typeof result.translated === "string" ? result.translated : "";
  const segments = (Array.isArray(result.segments) ? result.segments : [])
    .map((segment: Row) => ({
      text: String(segment?.text || ""),
      translated: String(segment?.translated || ""),
    }))
    .filter(
      (segment: { text: string; translated: string }) =>
        segment.text && segment.translated,
    );
  const dictionary = dictionaryView(result.dictionary);
  return {
    status: translated ? "completed" : "partial",
    translated,
    segments: translated ? segments : [],
    direction: `${result.sourceName || "原文"} → ${result.targetName || "译文"}`,
    providerId: String(result.provider?.id || ""),
    providerName: result.provider ? providerName(result.provider) : "",
    cached: result.cached === true,
    fallbackUsed: result.fallbackUsed === true,
    formulasProtected: Number(result.formulasProtected) || 0,
    glossaryApplied: Number(result.glossaryApplied) || 0,
    notes: (Array.isArray(result.warnings) ? result.warnings : [])
      .map(warningText)
      .filter(Boolean),
    dictionary,
    dictionaryMissing:
      !dictionary &&
      Boolean(result.dictionary) &&
      result.dictionary.found === false,
    ...(result.generation ? { generation: result.generation } : {}),
    ...(result.sourceSnapshot ? { sourceSnapshot: result.sourceSnapshot } : {}),
  };
}

/** One line under the translation: who translated, in which direction, from where. */
export function resultCaption(view: ResultView): string {
  const parts = [view.direction];
  if (view.providerName)
    parts.push(
      view.fallbackUsed
        ? `${view.providerName}（备用服务）`
        : view.providerName,
    );
  if (view.cached) parts.push("来自缓存");
  if(view.generation?.sent.model)parts.push(view.generation.confirmed.model?`模型 ${view.generation.confirmed.model}`:`模型 ${view.generation.sent.model}（服务未确认）`);
  if (view.formulasProtected)
    parts.push(`已保护 ${view.formulasProtected} 处公式或符号`);
  if (view.glossaryApplied) parts.push(`术语表用于 ${view.glossaryApplied} 处`);
  return parts.join(" · ");
}

export function dictionaryText(dictionary: DictionaryView): string {
  const lines = [
    dictionary.word + (dictionary.phonetic ? " " + dictionary.phonetic : ""),
  ];
  for (const meaning of dictionary.meanings)
    for (const definition of meaning.definitions)
      lines.push(
        `${meaning.label}：${definition.definition}` +
          (definition.example ? `（例：${definition.example}）` : ""),
      );
  lines.push(
    dictionary.attribution.text +
      (dictionary.attribution.sourceUrl
        ? " " + dictionary.attribution.sourceUrl
        : ""),
  );
  return lines.join("\n");
}

/** What "copy translation" puts on the clipboard. */
export function copyText(view: ResultView): string {
  if (view.translated) return view.translated;
  return view.dictionary ? dictionaryText(view.dictionary) : "";
}

/** Original and translation together, paragraph by paragraph when they pair up. */
export function bilingualText(original: string, view: ResultView): string {
  const source = original.trim();
  if (!view.translated)
    return [source, view.dictionary ? dictionaryText(view.dictionary) : ""]
      .filter(Boolean)
      .join("\n\n");
  if (view.segments.length > 1)
    return view.segments
      .map((segment) => `${segment.text}\n${segment.translated}`)
      .join("\n\n");
  return `${view.segments[0]?.text || source}\n\n${view.translated}`;
}

/**
 * Markdown for the note: `source` is the quoted original with its page links, as the reader
 * writes it for any selection; the translation follows and is marked as machine translation.
 */
export function translationNote(source: string, view: ResultView): string {
  const blocks = [source.trim()];
  if (view.translated)
    blocks.push(
      `**译文**（机器翻译 · ${[view.providerName, view.direction].filter(Boolean).join(" · ")}）`,
      view.translated,
    );
  if (view.dictionary) {
    const dictionary = view.dictionary;
    blocks.push(
      `**词典** ${dictionary.word}${dictionary.phonetic ? " " + dictionary.phonetic : ""}`,
      dictionary.meanings
        .flatMap((meaning) =>
          meaning.definitions.map(
            (definition) =>
              `- ${meaning.label}：${definition.definition}` +
              (definition.example ? `（例：${definition.example}）` : ""),
          ),
        )
        .join("\n"),
      dictionary.attribution.text +
        (dictionary.attribution.sourceUrl
          ? ` <${dictionary.attribution.sourceUrl}>`
          : ""),
    );
  }
  if(view.sourceSnapshot)blocks.push(`来源版本：${view.sourceSnapshot.contentSha256}；附件：${view.sourceSnapshot.attachmentKey}。`);
  if(view.generation){
    const generation=view.generation;
    blocks.push(`生成记录：请求模型 ${generation.requested.model||"服务默认"}；发送模型 ${generation.sent.model||"未指定"}；服务报告模型 ${generation.confirmed.model||"未知"}；思考程度 ${generation.sent.reasoningEffort||"服务默认"}（服务报告：${generation.confirmed.reasoningEffort||"未知"}）。`);
  }
  return blocks.filter(Boolean).join("\n\n") + "\n";
}

/* ---------------------------------------------------------------------------- failures */

export type FailureCategory =
  | "auth"
  | "quota"
  | "config"
  | "service"
  | "timeout"
  | "network"
  | "unsupported"
  | "unknown";
/** Something the user can do next; the popup turns each into a control or a hint. */
export type FailureStep =
  | "retry"
  | "switch-provider"
  | "open-services"
  | "open-translate-settings"
  | "shorten-selection"
  | "reselect";
export type TranslationFailure = {
  category: FailureCategory;
  code: string;
  title: string;
  /** The reason as Core worded it, without the module prefix. */
  message: string;
  steps: FailureStep[];
  retryable: boolean;
  providerId: string;
  providerName: string;
  /** Warnings that came with the failure, e.g. why the default service failed first. */
  notes: string[];
};

const failureTitles: Record<FailureCategory, string> = {
  auth: "密钥缺失或被服务拒绝",
  quota: "额度已用尽或请求过于频繁",
  config: "翻译服务的配置不完整",
  service: "翻译服务出错",
  timeout: "连接翻译服务超时",
  network: "无法连接翻译服务",
  unsupported: "所选服务无法翻译这段文本",
  unknown: "翻译没有完成",
};
const failureSteps: Record<FailureCategory, FailureStep[]> = {
  auth: ["open-services", "switch-provider"],
  quota: ["switch-provider", "open-services", "retry"],
  config: ["open-services", "open-translate-settings", "switch-provider"],
  service: ["retry", "switch-provider"],
  timeout: ["retry", "switch-provider"],
  network: ["retry"],
  unsupported: ["switch-provider"],
  unknown: ["retry"],
};
export const failureStepLabels: Record<FailureStep, string> = {
  retry: "重试",
  "switch-provider": "换一个翻译服务",
  "open-services": "打开 API 服务设置",
  "open-translate-settings": "打开翻译设置",
  "shorten-selection": "选区过长：请缩短选区或分段翻译",
  reselect: "请选择包含英文或中文的文本",
};

function category(value: unknown): FailureCategory {
  return typeof value === "string" && value in failureTitles
    ? (value as FailureCategory)
    : "unknown";
}

/** A failed `translate.run` (`status: "failed"`) in the user's terms. */
export function describeFailure(result: Row): TranslationFailure {
  const kind = category(result.category);
  const code = String(result.code || "");
  let title = failureTitles[kind];
  let steps = failureSteps[kind];
  if (code === "text-too-long") {
    title = "选区过长";
    steps = ["shorten-selection"];
  } else if (code === "language-unknown") {
    title = "无法识别这段文本的语言";
    steps = ["reselect"];
  } else if (code === "nothing-to-translate") {
    title = "选区中没有需要翻译的文字";
    steps = ["reselect"];
  }
  return {
    category: kind,
    code,
    title,
    message:
      String(result.message || "")
        .replace(/^翻译：/, "")
        .trim() || "没有收到失败原因。",
    steps,
    retryable:
      typeof result.retryable === "boolean"
        ? result.retryable
        : steps.includes("retry"),
    providerId: String(result.provider?.id || ""),
    providerName: result.provider ? providerName(result.provider) : "",
    notes: (Array.isArray(result.warnings) ? result.warnings : [])
      .map(warningText)
      .filter(Boolean),
  };
}

const errorPatterns: [RegExp, FailureCategory][] = [
  [/额度|请求过多|欠费|频率受限/, "quota"],
  [/密钥|凭据|拒绝了/, "auth"],
  [/超时/, "timeout"],
  [/无法连接|通信失败|网络|代理/, "network"],
  [
    /上限|只支持|不提供|无法识别源语言|最多翻译|没有需要翻译的文字/,
    "unsupported",
  ],
  [/API 地址|应用 ID|默认模型|未找到 API 服务|接口地址/, "config"],
  [/服务端出错|返回状态|返回 HTTP|返回错误码|空译文/, "service"],
];
/**
 * A rejected call, for example from a Core without `failureDetail`: the category is read
 * from the wording. Structured failures never come through here.
 */
export function failureFromError(error: unknown): TranslationFailure {
  const raw =
    typeof error === "string"
      ? error
      : error instanceof Error
        ? error.message
        : String(error ?? "");
  const message = raw.replace(/^翻译：/, "").trim();
  const kind =
    errorPatterns.find(([pattern]) => pattern.test(message))?.[1] || "unknown";
  return describeFailure({
    category: kind,
    message,
    code: /超过单次/.test(message)
      ? "text-too-long"
      : /无法识别源语言/.test(message)
        ? "language-unknown"
        : /没有需要翻译的文字/.test(message)
          ? "nothing-to-translate"
          : "",
  });
}

/* ---------------------------------------------------------------------------- shortcut */

export type KeyLike = {
  key: string;
  ctrlKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
  metaKey?: boolean;
};

function keyName(key: string): string {
  if (/^[a-z0-9]$/i.test(key)) return key.toUpperCase();
  if (/^f([1-9]|1[0-2])$/i.test(key)) return key.toUpperCase();
  return "";
}
/** "ctrl + shift+t" becomes "Ctrl+Shift+T"; anything that is not a usable shortcut is "". */
export function normalizeShortcut(value: unknown): string {
  if (typeof value !== "string") return "";
  const parts = value
    .split("+")
    .map((part) => part.trim().toLowerCase())
    .filter(Boolean);
  if (!parts.length) return "";
  const key = keyName(parts.at(-1)!);
  const modifiers = parts.slice(0, -1);
  if (
    !key ||
    modifiers.some(
      (part) => !["ctrl", "control", "alt", "shift"].includes(part),
    )
  )
    return "";
  const has = (...names: string[]) =>
    modifiers.some((part) => names.includes(part));
  const ctrl = has("ctrl", "control"),
    alt = has("alt"),
    shift = has("shift");
  // A plain letter or digit, also with Shift alone, would swallow typing.
  if (!ctrl && !alt && !/^F\d+$/.test(key)) return "";
  return [ctrl && "Ctrl", alt && "Alt", shift && "Shift", key]
    .filter(Boolean)
    .join("+");
}
/** The shortcut a key press spells; "" while only modifier keys are down. */
export function shortcutFromEvent(event: KeyLike): string {
  if (event.metaKey) return "";
  return normalizeShortcut(
    [
      event.ctrlKey && "Ctrl",
      event.altKey && "Alt",
      event.shiftKey && "Shift",
      event.key,
    ]
      .filter(Boolean)
      .join("+"),
  );
}
export function matchesShortcut(event: KeyLike, shortcut: string): boolean {
  return Boolean(shortcut) && shortcutFromEvent(event) === shortcut;
}

/** Shortcuts the workbench and the PDF reader already use. */
const reservedShortcuts: Record<string, string> = {
  "Ctrl+A": "全选",
  "Ctrl+B": "显示或隐藏侧栏",
  "Ctrl+C": "复制",
  "Ctrl+F": "查找",
  "Ctrl+K": "命令面板",
  "Ctrl+O": "打开 PDF",
  "Ctrl+P": "打印",
  "Ctrl+R": "重新加载",
  "Ctrl+S": "保存笔记",
  "Ctrl+V": "粘贴",
  "Ctrl+W": "关闭标签",
  "Ctrl+X": "剪切",
  "Ctrl+Y": "重做",
  "Ctrl+Z": "撤销",
  "Ctrl+Shift+T": "恢复关闭的标签",
  "Alt+F4": "关闭窗口",
  F5: "重新加载",
  F11: "全屏",
  F12: "开发者工具",
};
/** Why a shortcut cannot be used; "" when it can. */
export function shortcutProblem(shortcut: string): string {
  if (!shortcut) return "";
  const normalized = normalizeShortcut(shortcut);
  if (!normalized)
    return "快捷键需要包含 Ctrl 或 Alt 和一个字母、数字，或单独使用 F1–F12。";
  const taken = reservedShortcuts[normalized];
  return taken ? `${normalized} 已用于“${taken}”，请换一个组合。` : "";
}
