/**
 * API services: what the form shows, what it sends and how a service's state reads.
 * Core is the authority on every rule here; the form repeats the cheap ones so that a
 * mistake is named next to the field instead of after a round trip.
 *
 * A key is never part of this model: it goes straight from its input to
 * `providers.secret.set` and is never read back.
 *
 * No React and no Tauri imports: `tests/settings-*.test.mjs` import this file directly.
 */
import type { Row } from "../../shared/api";
import { formatDuration, formatTime, own } from "./format.ts";

export type ProviderForm = {
  id: string;
  type: string;
  builtin: boolean;
  /** A custom service that has not been saved yet. */
  isNew: boolean;
  name: string;
  baseUrl: string;
  appId: string;
  email: string;
  /** One model per line. */
  models: string;
  defaultModel: string;
  fallbackModel: string;
  timeoutSeconds: string;
  capabilities: string[];
  authMode?: string;
};

export type Tone = "success" | "warning" | "error" | "idle";

export const providerTypeLabels: Record<string, string> = {
  mymemory: "MyMemory 翻译（免费）",
  "free-dictionary": "Free Dictionary 英文词典（免费）",
  deepl: "DeepL 翻译",
  youdao: "有道智云翻译",
  "openai-compatible": "OpenAI 兼容接口（自定义）",
  "anthropic-messages": "Anthropic Messages（自定义）",
};
export const capabilityLabels: Record<string, string> = {
  chat: "对话",
  translate: "翻译",
  dictionary: "词典",
};
/** A capability or service type in words; an unknown one is shown as it is. */
export function capabilityLabel(capability: unknown): string {
  return own(capabilityLabels, capability) || String(capability ?? "");
}
export function providerTypeLabel(type: unknown): string {
  return own(providerTypeLabels, type) || String(type ?? "");
}
/** The capabilities of a service, joined for display. */
export function capabilityList(provider: Row, separator = "、"): string {
  return (Array.isArray(provider.capabilities) ? provider.capabilities : [])
    .map(capabilityLabel)
    .join(separator);
}
/**
 * Capabilities a custom service can be given: only what Core can actually call. Dictionary
 * lookups exist for the built-in dictionary only; embeddings and literature search are not
 * implemented and are therefore not offered.
 */
export const customCapabilities: [string, string, string][] = [
  ["chat", "对话", "用于 AI 总结等由你选择该服务的任务"],
  ["translate", "翻译", "用于划词翻译"],
];
export const failureLabels: Record<string, string> = {
  auth: "凭据被拒绝",
  quota: "额度用尽或请求过于频繁",
  config: "地址或模型配置有误",
  service: "服务端出错",
  timeout: "连接超时",
  network: "网络不通",
  unsupported: "不支持这项能力",
};

const fieldLabels: Record<string, string> = {
  id: "服务标识",
  name: "服务名称",
  baseUrl: "API 地址",
  appId: "应用 ID",
  email: "邮箱",
  models: "模型列表",
  defaultModel: "默认模型",
  fallbackModel: "备用模型",
  timeoutSeconds: "超时",
  capabilities: "能力",
};
export function providerFieldLabel(field: string): string {
  return own(fieldLabels, field) || field;
}

/** Which inputs a service type has. The key input is separate and never part of the form. */
export function providerFields(type: string): string[] {
  switch (type) {
    case "mymemory":
      return ["email", "baseUrl", "timeoutSeconds"];
    case "free-dictionary":
      return ["baseUrl", "timeoutSeconds"];
    case "deepl":
      return ["baseUrl", "timeoutSeconds"];
    case "youdao":
      return ["appId", "baseUrl", "timeoutSeconds"];
    default:
      return [
        "name",
        "baseUrl",
        "models",
        "defaultModel",
        "fallbackModel",
        "capabilities",
        "timeoutSeconds",
      ];
  }
}
/** What the key is called for this service, or "" when it has none. */
export function keyLabel(provider: Row): string {
  if (provider.keyRequired !== true) return "";
  if (provider.type === "youdao") return "应用密钥";
  if (provider.type === "deepl") return "DeepL API Key";
  return "API Key";
}

/** Where keys are kept, in the user's words. */
export function storageLabel(backend: unknown): string {
  if (backend === "windows-credential-manager")
    return "Windows 凭据管理器（仅本机、当前 Windows 用户）";
  if (backend === "memory") return "内存（仅测试环境，不会保留）";
  return "系统凭据存储";
}

/** Text shaped like a credential. Mirrors the check Core applies before it stores a field. */
export function secretLike(value: unknown): boolean {
  const lower = String(value ?? "")
    .trim()
    .toLowerCase();
  return (
    lower.startsWith("sk-") ||
    lower.startsWith("bearer ") ||
    lower.startsWith("deepl-auth-key ")
  );
}
function credentialParameter(name: string): boolean {
  const normal = name.toLowerCase().replace(/[_-]/g, "");
  return ["key", "token", "secret", "password", "signature", "auth"].some(
    (word) => normal.includes(word),
  );
}

/** Model names, one per line or separated by commas; duplicates and blanks removed. */
export function parseModels(value: string): string[] {
  const seen = new Set<string>();
  for (const entry of value.split(/[\n,，;；]+/)) {
    const model = entry.trim();
    if (model && model.length <= 120) seen.add(model);
  }
  return [...seen].slice(0, 50);
}

/**
 * A valid identifier derived from the name, distinct from the ones already in use.
 *
 * Keys are stored on this computer under the identifier, for every workspace alike. `token`
 * (a few random characters chosen by the caller) keeps a new service from ending up with the
 * identifier, and thereby the key, of an unrelated service in another workspace.
 */
export function suggestProviderId(
  name: string,
  taken: string[],
  token = "",
): string {
  const suffix = token
    .toLowerCase()
    .replace(/[^a-z0-9]/g, "")
    .slice(0, 8);
  const slug =
    name
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, suffix ? 26 : 32)
      .replace(/-+$/, "") || "service";
  const base = suffix ? `${slug}-${suffix}` : slug;
  let candidate = base;
  for (let n = 2; taken.includes(candidate); n += 1) candidate = `${base}-${n}`;
  return candidate;
}

function hostOf(value: unknown): string {
  try {
    return new URL(String(value ?? "").trim()).host;
  } catch {
    return "";
  }
}
/**
 * A saved key is sent to wherever the address points. Says so when the form moves the
 * address to another host, before the change is saved. "" when nothing needs saying.
 */
export function keyDestinationWarning(
  provider: Row | undefined,
  form: ProviderForm,
): string {
  if (!provider || provider.hasKey !== true) return "";
  const before = hostOf(provider.baseUrl) || hostOf(provider.defaultBaseUrl);
  const after = hostOf(form.baseUrl) || hostOf(provider.defaultBaseUrl);
  if (!after || before === after) return "";
  return `保存后，已保存的密钥会发送到新的地址 ${after}${before ? `（原来是 ${before}）` : ""}。如果这不是同一家服务，请先清除或替换密钥。`;
}
/**
 * A service that was just created and already has a key: a key was saved under the same
 * identifier before, most likely in another workspace. "" when the service has no key.
 */
export function inheritedKeyWarning(saved: Row): string {
  if (saved.hasKey !== true) return "";
  return `这台电脑上已经保存过标识为“${String(saved.id)}”的服务密钥（可能来自其他工作区），它会用于这项服务，并发送到上面填写的地址。如果这不是同一家服务，请立即清除或替换密钥。`;
}

export function emptyProviderForm(): ProviderForm {
  return {
    id: "",
    type: "openai-compatible",
    builtin: false,
    isNew: true,
    name: "",
    baseUrl: "",
    appId: "",
    email: "",
    models: "",
    defaultModel: "",
    fallbackModel: "",
    timeoutSeconds: "60",
    capabilities: ["chat"],
    authMode: "bearer",
  };
}
export function providerForm(provider: Row): ProviderForm {
  const text = (value: unknown) => (typeof value === "string" ? value : "");
  return {
    id: text(provider.id),
    type: text(provider.type),
    builtin: provider.builtin === true,
    isNew: false,
    name: text(provider.name),
    baseUrl: text(provider.baseUrl),
    appId: text(provider.appId),
    email: text(provider.email),
    models: (Array.isArray(provider.models) ? provider.models : []).join("\n"),
    defaultModel: text(provider.defaultModel),
    fallbackModel: text(provider.fallbackModel),
    timeoutSeconds: String(provider.timeoutSeconds ?? 20),
    capabilities: Array.isArray(provider.capabilities)
      ? provider.capabilities.filter((c: unknown) => typeof c === "string")
      : [],
    authMode: text(provider.authMode) || (provider.type === "anthropic-messages" ? "x-api-key" : "bearer"),
  };
}

export type FieldProblem = { field: string; message: string };

function addressProblem(value: string): string | undefined {
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    return "API 地址格式无效，应类似 https://api.example.com/v1";
  }
  if (url.username || url.password)
    return "API 地址中不能包含用户名或密码；密钥只能填写在密钥一栏";
  const loopback = ["localhost", "127.0.0.1", "[::1]", "::1"].includes(
    url.hostname,
  );
  if (url.protocol !== "https:" && !(url.protocol === "http:" && loopback))
    return "API 地址必须使用 HTTPS（本机服务可使用 http://127.0.0.1）";
  for (const [name, parameter] of url.searchParams)
    if (credentialParameter(name) || secretLike(parameter))
      return "API 地址中带有密钥参数。请去掉该参数，密钥只能填写在密钥一栏";
  return undefined;
}

/**
 * Problems that can be named before anything is sent. A key pasted into another field is
 * the first thing looked for: it must never reach the settings database.
 */
export function validateProviderForm(
  form: ProviderForm,
  takenIds: string[],
): FieldProblem[] {
  const problems: FieldProblem[] = [];
  const fields = providerFields(form.type);
  const custom = !form.builtin;
  const pasted: [string, string][] = [
    ["name", form.name],
    ["appId", form.appId],
    ["email", form.email],
    ["defaultModel", form.defaultModel],
    ["fallbackModel", form.fallbackModel],
    ...parseModels(form.models).map((model): [string, string] => [
      "models",
      model,
    ]),
  ];
  for (const [field, value] of pasted)
    if (secretLike(value) && !problems.some((p) => p.field === field))
      problems.push({
        field,
        message: `“${providerFieldLabel(field)}”里像是填了密钥。密钥只能填写在密钥一栏，由系统凭据管理器保存；这里的内容会进入设置数据库。`,
      });
  if (custom && form.isNew) {
    const id = form.id.trim();
    if (!/^[a-z0-9-]{1,40}$/.test(id))
      problems.push({
        field: "id",
        message: "服务标识只能包含小写字母、数字和连字符（最多 40 个字符）",
      });
    else if (takenIds.includes(id))
      problems.push({ field: "id", message: "已有同名标识的服务" });
  }
  if (custom && !form.name.trim())
    problems.push({ field: "name", message: "自定义服务需要名称" });
  const address = form.baseUrl.trim();
  if (custom && !address)
    problems.push({ field: "baseUrl", message: "需要填写 API 地址" });
  else if (address) {
    const problem = addressProblem(address);
    if (problem) problems.push({ field: "baseUrl", message: problem });
  }
  if (fields.includes("defaultModel")) {
    const chosen = form.defaultModel.trim();
    if (!chosen)
      problems.push({ field: "defaultModel", message: "需要填写默认模型" });
    else if (chosen === form.fallbackModel.trim())
      problems.push({
        field: "fallbackModel",
        message: "备用模型应与默认模型不同",
      });
  }
  if (fields.includes("capabilities") && !form.capabilities.length)
    problems.push({ field: "capabilities", message: "至少选择一项能力" });
  const timeout = Number(form.timeoutSeconds);
  if (!Number.isInteger(timeout) || timeout < 3 || timeout > 600)
    problems.push({
      field: "timeoutSeconds",
      message: "超时为 3 到 600 秒之间的整数",
    });
  return problems;
}

/** Arguments of `providers.save`. Never contains a key. */
export function providerPayload(form: ProviderForm): Row {
  const models = parseModels(form.models);
  for (const model of [form.defaultModel.trim(), form.fallbackModel.trim()])
    if (model && !models.includes(model)) models.push(model);
  return {
    id: form.id.trim(),
    type: form.type,
    authMode: form.authMode || (form.type === "anthropic-messages" ? "x-api-key" : "bearer"),
    name: form.name.trim(),
    baseUrl: form.baseUrl.trim(),
    appId: form.appId.trim(),
    email: form.email.trim(),
    defaultModel: form.defaultModel.trim(),
    fallbackModel: form.fallbackModel.trim(),
    models,
    timeoutSeconds: Number(form.timeoutSeconds),
    capabilities: form.capabilities.filter((capability) =>
      customCapabilities.some(([id]) => id === capability),
    ),
  };
}

/** The field a refusal from Core is about, so it can be shown next to that field. */
export function saveErrorField(
  message: string,
  form: ProviderForm,
): string | undefined {
  if (message.includes("疑似密钥")) {
    if (message.includes("模型列表")) return "models";
    if (message.includes("API 地址")) return "baseUrl";
    return (
      ["name", "appId", "email", "defaultModel", "fallbackModel"] as const
    ).find((field) => secretLike(form[field]));
  }
  if (message.includes("服务标识")) return "id";
  if (message.includes("需要名称")) return "name";
  if (message.includes("API 地址")) return "baseUrl";
  const tooLong = /^(\w+) 过长/.exec(message);
  return tooLong ? tooLong[1] : undefined;
}

/** A remembered or fresh connection test, in words. Only a real request counts. */
export function testView(test: Row | null | undefined): {
  tone: Tone;
  label: string;
  detail: string;
} {
  if (!test || typeof test !== "object")
    return {
      tone: "idle",
      label: "未测试",
      detail: "还没有发出过真实请求，无法确认此服务现在可用。",
    };
  const when = formatTime(test.testedAt);
  const model = test.testedModel || test.model;
  const about = [
    own(capabilityLabels, test.capability) || "",
    model ? `模型 ${model}` : "",
    formatDuration(test.elapsedMs),
  ]
    .filter(Boolean)
    .join(" · ");
  if (test.status === "ok") {
    // `fresh` is absent on the result of a test that has just been made.
    if (test.fresh === false)
      return {
        tone: "idle",
        label: "上次测试已过期",
        detail: `${when} 的真实请求成功，但已超过 ${test.freshForHours || 24} 小时，不能代表现在的状态。`,
      };
    return {
      tone: "success",
      label: "已验证",
      detail: `${when} 的真实请求成功并返回了内容${about ? `（${about}）` : ""}。`,
    };
  }
  const category = own(failureLabels, test.category) || "请求失败";
  return {
    tone: test.fresh === false ? "idle" : "error",
    label:
      test.fresh === false ? "上次测试失败（已过期）" : `测试失败：${category}`,
    detail: `${when ? `${when}：` : ""}${test.message || category}`,
  };
}

/** One line for the list of services. */
export function providerState(provider: Row): { tone: Tone; label: string } {
  if (provider.ready !== true) {
    const missing = Array.isArray(provider.missing) ? provider.missing : [];
    return {
      tone: "warning",
      label: missing.length
        ? `未配置完成：缺少${missing.join("、")}`
        : "未配置完成",
    };
  }
  const view = testView(provider.lastTest);
  return {
    tone: view.tone,
    label: provider.lastTest ? view.label : "已配置，未测试",
  };
}

/**
 * What a test request sends and what it costs, shown before the user confirms it.
 * `model` names the model when it is not the default one.
 */
export function testNotice(provider: Row, model?: string): string {
  const name = provider.name || provider.id;
  if (provider.type === "mymemory")
    return `将向 ${name} 发送一句固定的英文示例（约 42 个字符，计入免费额度）。`;
  if (provider.type === "free-dictionary")
    return `将向 ${name} 查询一个固定的英文单词。免费，不需要密钥。`;
  if (provider.type === "openai-compatible")
    return `将向 ${name} 发送一次真实请求（一句固定的短文本，使用${model ? `模型 ${model}` : "默认模型"}）。费用按该服务的规则由服务方收取。`;
  return `将向 ${name} 发送一句固定的英文示例（约 42 个字符）。会计入该服务的字符用量。`;
}
