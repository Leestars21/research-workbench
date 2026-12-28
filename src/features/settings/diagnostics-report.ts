/**
 * The composed diagnostics report: the checks Core reports joined with the agent connection
 * (which only the desktop shell can see), the folded technical view and the text that can be
 * copied.
 *
 * "AI 模型连接" is verified only by a real answer: an inference test made in this session
 * through the current connection, or a recent `providers.test` of an API service. A
 * protocol handshake is never enough.
 *
 * No React and no Tauri imports: `tests/diagnostics-*.test.mjs` import this file directly.
 */
import type { Row } from "../../shared/api";
import { modelRunObservation } from "../agents/model-run-observation.ts";
import { formatDuration, formatTime, own } from "./format.ts";
import {
  asNumber as number,
  asStatus as statusOf,
  asText as text,
  diagnosticCheckIds,
  diagnosticStatusLabels,
  diagnosticTitles,
  factRow as fact,
  failureAdvice,
  finishView as finish,
  pendingCheck as pending,
  presentCheck,
  retryFix as retry,
  serviceTestFix as serviceTest,
  settingsFix as toSettings,
  type DiagnosticCheckId,
  type DiagnosticFact,
  type DiagnosticRoute,
  type DiagnosticStatus,
  type DiagnosticView,
  type Fix,
} from "./diagnostics-model.ts";
import { failureLabels } from "./provider-model.ts";

/* ------------------------------------------------------------------------ agent state */

/** The fields of `agent.state` that diagnostics shows. Session identifiers are left out. */
export type AgentObservation = {
  available: boolean;
  /** Why the state could not be read, when `available` is false. */
  problem: string;
  connected: boolean;
  inferenceReady: boolean;
  busy: boolean;
  adapter: string;
  agentKind: string;
  backendInstance: string;
  mode: string;
  authStatus: string;
  accountType: string;
  runtimeHomeMismatch: boolean;
  commandPath: string;
  commandVersion: string;
  codexHome: string;
  model: string;
  modelCount: number;
  pendingApprovals: number;
  costsAcknowledged: boolean;
  loginInProgress: boolean;
};
export function observeAgent(
  state: Row | undefined,
  problem = "",
): AgentObservation {
  const value: Row = state && typeof state === "object" ? state : {};
  return {
    available: Boolean(state) && !problem,
    problem,
    connected: value.connected === true,
    inferenceReady: value.inferenceReady === true,
    busy: Boolean(value.turnId),
    adapter: text(value.adapter),
    agentKind: value.agentKind === "claude-code" || value.adapter === "claude-cli" ? "claude-code" : "codex",
    backendInstance: text(value.backendInstance),
    mode: text(value.mode),
    authStatus: text(value.authStatus),
    accountType: text(value.accountType),
    runtimeHomeMismatch: value.runtimeHomeMismatch === true,
    commandPath: text(value.commandPath),
    commandVersion: text(value.commandVersion),
    codexHome: text(value.codexHome),
    model: text(value.model),
    modelCount: Array.isArray(value.models) ? value.models.length : 0,
    pendingApprovals: number(value.pendingApprovals),
    costsAcknowledged: value.costsAcknowledged === true,
    loginInProgress: Boolean(value.loginId),
  };
}
/** Identifies one connection: a test made through another connection proves nothing. */
export function agentFingerprint(agent: AgentObservation): string {
  return agent.connected
    ? [agent.agentKind, agent.adapter, agent.backendInstance, agent.mode, agent.commandPath, agent.codexHome].join("|")
    : "";
}
const modeLabels: Record<string, string> = {
  subscription: "官方 ChatGPT 订阅",
  "existing-cli": "沿用当前 CLI（按现有提供方计费）",
  acp: "ACP 后端",
};
export function agentModeLabel(agent: AgentObservation): string {
  return own(modeLabels, agent.mode) || agent.mode || "未连接";
}
/** Why a connected agent cannot answer, by the state the runtime reports. */
export function notReadyReason(agent: AgentObservation): string {
  switch (agent.authStatus) {
    case "login_in_progress":
      return "官方登录流程还没有完成";
    case "login_unverified_in_current_identity":
      return "当前运行身份的 Codex 目录与命令行用户目录不同，无法核验你的登录";
    case "api_provider_not_enabled":
      return "Codex 当前使用 API Key 账户；订阅模式不会启用收费的 API 提供方";
    case "existing_cli_auth_unverified":
      return "沿用的 CLI 提供方要求 OpenAI 认证，但没有检测到账户";
    case "diagnostics_only":
      return "当前连接只用于诊断，没有授权推理";
    default:
      return "没有确认官方 ChatGPT 登录";
  }
}

/** Outcome of the inference test of this session. Never persisted. */
export type InferenceResult = {
  status: DiagnosticStatus;
  code:
    | "inference-verified"
    | "inference-failed"
    | "inference-busy"
    | "inference-cancelled";
  message: string;
  /** Failure category of the model route, when it failed. */
  category: string;
  model: string;
  elapsedMs: number;
  at: string;
  /** Connection the test went through; see `agentFingerprint`. */
  fingerprint: string;
  modelRunId?: string;
  activity?: Row;
};
const inferenceFailures: Record<string, string> = {
  auth: "登录或凭据被拒绝",
  quota: "订阅用量或额度已用尽",
  config: "模型或连接配置有误",
  service: "模型服务出错",
  timeout: "等待回答超时",
  network: "网络不通",
  "not-ready": "连接尚未准备好",
  "needs-confirmation": "需要先确认费用",
  unknown: "原因未知",
};
/**
 * Classifies what `host.models.run` returned or threw. Only a non-empty answer verifies the
 * model; a busy agent or a cancelled request says nothing about it.
 */
export function inferenceOutcome(
  outcome: { result?: Row; error?: unknown },
  fingerprint: string,
  at: string,
): InferenceResult {
  const base = { fingerprint, at, category: "", model: "", elapsedMs: 0, ...modelRunObservation(outcome.result || outcome.error) };
  if (outcome.result) {
    const answer = text(outcome.result.text).trim();
    const facts = {
      ...base,
      model: text(outcome.result.model),
      elapsedMs: number(outcome.result.elapsedMs),
    };
    if (answer)
      return {
        ...facts,
        status: "verified",
        code: "inference-verified",
        message: `模型给出了真实回答（${answer.length} 个字符）。`,
      };
    return {
      ...facts,
      status: "failed",
      code: "inference-failed",
      category: "service",
      message: "请求完成了，但模型没有返回任何内容。",
    };
  }
  const error = outcome.error as Row | undefined;
  const category = text(error?.category) || "unknown";
  const detail = scrubSecrets(
    text(error?.message) ||
      (typeof outcome.error === "string" ? outcome.error : ""),
  );
  if (category === "busy")
    return {
      ...base,
      status: "not-run",
      code: "inference-busy",
      category,
      message: "Agent 正在回答其他问题，这次没有发出测试。",
    };
  if (category === "cancelled")
    return {
      ...base,
      status: "not-run",
      code: "inference-cancelled",
      category,
      message: "测试已取消。",
    };
  return {
    ...base,
    status: "failed",
    code: "inference-failed",
    category,
    message: `${own(inferenceFailures, category) || inferenceFailures.unknown}${detail ? `：${detail}` : ""}`,
  };
}

/* ------------------------------------------------------------------------------ routes */

type RoutePart = {
  route: DiagnosticRoute;
  code: string;
  causes: string[];
  fixes: Fix[];
};
/** One API service as a route: its own status, a sentence and what to do about it. */
function servicePart(service: Row): RoutePart {
  const name = text(service.name) || text(service.id);
  const test: Row = service.lastTest || {};
  const when = formatTime(test.testedAt);
  const base = {
    id: `service:${text(service.id)}`,
    label: `API 服务“${name}”`,
  };
  const code = text(service.code);
  switch (code) {
    case "tested-ok":
      return {
        route: {
          ...base,
          status: "verified",
          summary: `${when} 的真实请求成功${test.model ? `（模型 ${test.model}）` : ""}。`,
        },
        code,
        causes: [],
        fixes: [],
      };
    case "test-failed": {
      const advice = failureAdvice(text(test.category), service);
      return {
        route: {
          ...base,
          status: "failed",
          summary: `${when} 的测试请求失败：${text(test.message) || own(failureLabels, test.category) || "原因未知"}`,
          fix: advice.fixes[0],
        },
        code,
        causes: advice.causes,
        fixes: advice.fixes,
      };
    }
    case "incomplete": {
      const missing = Array.isArray(service.missing) ? service.missing : [];
      const fix = toSettings(
        "models",
        "补全该服务的配置。",
        "打开 API 服务设置",
      );
      return {
        route: {
          ...base,
          status: "not-run",
          summary: `尚未配置完成${missing.length ? `，缺少${missing.join("、")}` : ""}。`,
          fix,
        },
        code,
        causes: [],
        fixes: [fix],
      };
    }
    case "test-stale": {
      const fix = serviceTest(service);
      return {
        route: {
          ...base,
          status: "not-run",
          summary: `上次测试在 ${when}，已超过 ${test.freshForHours || 24} 小时，不能代表现在的状态。`,
          fix,
        },
        code,
        causes: [],
        fixes: [fix],
      };
    }
    default: {
      const fix = serviceTest(service);
      return {
        route: {
          ...base,
          status: "not-run",
          summary: "已配置，但还没有发出过真实请求。",
          fix,
        },
        code: code || "not-tested",
        causes: [],
        fixes: [fix],
      };
    }
  }
}

/** An inference test older than this no longer says how the connection behaves now. */
const INFERENCE_FRESH_HOURS = 24;

function agentPart(
  agent: AgentObservation,
  inference: InferenceResult | undefined,
  canTest: boolean,
  now: string,
): RoutePart {
  const base = { id: "agent", label: "Agent（Codex / ACP）" };
  const openAgent = (message: string): Fix => ({
    text: message,
    action: { kind: "agent" },
    actionLabel: "打开 Agent 面板",
  });
  if (!agent.available)
    return {
      route: {
        ...base,
        status: "not-run",
        summary: `无法取得 Agent 连接状态${agent.problem ? `：${agent.problem}` : "。"}`,
      },
      code: "agent-state-unavailable",
      causes: ["Agent 的连接状态只在桌面程序中可用。"],
      fixes: [retry("在桌面程序中重试。")],
    };
  if (!agent.connected) {
    const fix = openAgent("打开 Agent 面板，选择连接方式并点击“连接”。");
    return {
      route: {
        ...base,
        status: "not-run",
        summary: "尚未连接 Codex 或 ACP Agent。",
        fix,
      },
      code: "agent-disconnected",
      causes: [
        "还没有在 Agent 面板中连接。",
        "上一次连接已断开（Agent 程序退出，或切换了连接方式）。",
      ],
      fixes: [
        fix,
        toSettings(
          "models",
          "检查“AI 模型与 Agent”中的 Codex 程序与用户目录。",
          "打开 Agent 设置",
        ),
      ],
    };
  }
  if (!agent.inferenceReady) {
    const fix = openAgent(
      "在 Agent 面板中查看连接状态，完成登录或检查提供方后重新连接。",
    );
    return {
      route: {
        ...base,
        status: "failed",
        summary: `协议握手成功，但当前连接不能推理：${notReadyReason(agent)}。握手成功不等于模型可用。`,
        fix,
      },
      code: "agent-not-ready",
      causes: [
        `${notReadyReason(agent)}。`,
        "ChatGPT 订阅与 API 额度是两回事：订阅模式不会改用 API Key 计费。",
      ],
      fixes: [
        fix,
        {
          text: "查看连接与登录帮助。",
          action: { kind: "help", topic: "codex" },
          actionLabel: "连接帮助",
        },
      ],
    };
  }
  // A test counts for the connection it went through, and only while it is recent.
  const matching =
    inference && inference.fingerprint === agentFingerprint(agent)
      ? inference
      : undefined;
  const ageHours = matching
    ? (Date.parse(now) - Date.parse(matching.at)) / 3_600_000
    : 0;
  const stale =
    Boolean(matching) && !(ageHours >= 0 && ageHours < INFERENCE_FRESH_HOURS);
  const current = stale ? undefined : matching;
  const test: Fix = canTest
    ? {
        text: "发送一次测试推理：向当前连接的模型提一个固定的短问题并等待回答。会消耗少量订阅用量或提供方额度。",
        action: { kind: "test-inference" },
        actionLabel: "测试推理",
      }
    : {
        text: "当前界面没有接入模型调用，不能在这里测试推理。可以在 Agent 面板中提一个问题来确认。",
        action: { kind: "agent" },
        actionLabel: "打开 Agent 面板",
      };
  if (current?.status === "verified") {
    const detail = [current.model, formatDuration(current.elapsedMs)]
      .filter(Boolean)
      .join("，");
    return {
      route: {
        ...base,
        status: "verified",
        summary: `${formatTime(current.at)} 的测试推理得到了真实回答${detail ? `（${detail}）` : ""}。`,
      },
      code: current.code,
      causes: [],
      fixes: [],
    };
  }
  if (current?.status === "failed")
    return {
      route: {
        ...base,
        status: "failed",
        summary: `测试推理失败：${current.message}`,
        fix: test,
      },
      code: current.code,
      causes: [
        current.category === "quota"
          ? "订阅的用量或提供方的额度已用尽。"
          : current.category === "auth"
            ? "登录已失效，或提供方拒绝了凭据。"
            : current.category === "timeout" || current.category === "network"
              ? "网络不通、需要代理，或模型服务响应过慢。"
              : "模型服务拒绝或没有完成这次请求。",
      ],
      fixes: [openAgent("在 Agent 面板中查看连接状态和错误信息。"), test],
    };
  return {
    route: {
      ...base,
      status: "not-run",
      summary: agent.busy
        ? "协议握手成功，Agent 正在回答其他问题；还没有做过测试推理。"
        : stale && matching
          ? `协议握手成功；上次测试推理在 ${formatTime(matching.at)}，已超过 ${INFERENCE_FRESH_HOURS} 小时，不能代表现在的状态。`
          : current
            ? `协议握手成功；${current.message}`
            : "协议握手成功，连接已就绪，但还没有做过真实推理。握手成功不等于模型能回答。",
      fix: test,
    },
    code: stale
      ? "inference-stale"
      : current
        ? current.code
        : "inference-not-tested",
    causes: [],
    fixes: [test],
  };
}

/**
 * "AI 模型连接": the agent connection and every API service that can answer a chat request.
 * Verified only by a real answer: an inference test of this session through the current
 * connection, or a recent `providers.test` of a service. Each route keeps its own status;
 * the item is verified when a route is and none has failed.
 */
export function presentModels(
  coreItem: Row | undefined,
  agent: AgentObservation,
  inference: InferenceResult | undefined,
  options: {
    canTestInference: boolean;
    /** Why the API services could not be read, when that check itself failed. */
    servicesProblem?: string;
    /** The current time (ISO); an inference test is only counted while it is recent. */
    now?: string;
  },
): DiagnosticView {
  const services: Row[] = Array.isArray(coreItem?.facts?.services)
    ? coreItem.facts.services
    : [];
  const parts = [
    agentPart(
      agent,
      inference,
      options.canTestInference,
      options.now || new Date().toISOString(),
    ),
    ...services.map(servicePart),
  ];
  if (options.servicesProblem)
    // Unknown is not "none configured": the failed read is shown as what it is.
    parts.push({
      route: {
        id: "services",
        label: "API 服务",
        status: "failed",
        summary: `无法读取 API 服务的状态：${options.servicesProblem}`,
      },
      code: "services-unavailable",
      causes: [],
      fixes: [retry("重新检查。")],
    });
  const routes = parts.map((part) => part.route);
  const verified = routes.filter((route) => route.status === "verified");
  const failed = routes.filter((route) => route.status === "failed").length;
  const status: DiagnosticStatus =
    verified.length && !failed
      ? "verified"
      : verified.length
        ? "partial"
        : failed
          ? "failed"
          : "not-run";
  // With several routes, each cause and repair says which route it is about.
  const labelled = (part: RoutePart, value: string) =>
    parts.length > 1 ? `${part.route.label}：${value}` : value;
  const troubled = parts.filter((part) => part.route.status !== "verified");
  const explanation = {
    verified: `${verified.map((route) => route.label).join("、")}已通过真实请求验证。`,
    partial: "有的模型连接已通过真实请求验证，有的不可用。各条路线的状态见下。",
    failed: "目前没有一条经过验证可用的模型连接。各条路线的状态见下。",
    "not-run": "还没有任何模型连接经过真实请求验证。各条路线的状态见下。",
  }[status];
  const view = finish("models", status, parts[0].code, {
    headline: {
      verified: "可用",
      partial: "部分可用",
      failed: "不可用",
      "not-run": "未验证",
    }[status],
    explanation,
    causes: troubled.flatMap((part) =>
      part.causes.map((cause) => labelled(part, cause)),
    ),
    fixes: [
      ...troubled.flatMap((part) =>
        part.fixes.map((fix) => ({ ...fix, text: labelled(part, fix.text) })),
      ),
      ...(services.length || options.servicesProblem
        ? []
        : [
            toSettings(
              "models",
              "需要通过 API 调用模型时，可以在“API 服务”中添加 OpenAI 兼容的服务（按该服务的规则另行计费）。",
              "打开 API 服务设置",
            ),
          ]),
    ],
    facts: agent.connected
      ? [
          ...fact("连接方式", agentModeLabel(agent)),
          ...fact(
            "Agent 程序",
            [agent.commandPath, agent.commandVersion]
              .filter(Boolean)
              .join(" · "),
          ),
        ]
      : [],
    hints: [
      "ChatGPT 订阅不等于 OpenAI API 额度。Agent（Codex 订阅或沿用当前 CLI）与 API 服务是两条独立的路线，互不替代，也不会自动切换。",
    ],
  });
  return { ...view, routes };
}

/**
 * The eight items of the default view, in order. A check that did not report is not run,
 * and a check whose latest run failed says so instead of showing an older result.
 */
export function presentReport(
  report: Row | undefined,
  agent: AgentObservation,
  inference: InferenceResult | undefined,
  options: {
    canTestInference: boolean;
    problems?: Partial<Record<DiagnosticCheckId, string>>;
    now?: string;
  },
): DiagnosticView[] {
  const items: Row[] = Array.isArray(report?.items) ? report.items : [];
  return diagnosticCheckIds.map((id) => {
    const item = items.find((entry) => entry?.id === id);
    const problem = options.problems?.[id];
    if (id === "models")
      return presentModels(problem ? undefined : item, agent, inference, {
        canTestInference: options.canTestInference,
        servicesProblem: problem,
        now: options.now,
      });
    if (problem || !item) return pending(id, problem);
    return presentCheck(item);
  });
}

export function statusCounts(
  views: DiagnosticView[],
): Record<DiagnosticStatus, number> {
  const counts: Record<DiagnosticStatus, number> = {
    verified: 0,
    partial: 0,
    "not-run": 0,
    failed: 0,
  };
  for (const view of views) counts[view.status] += 1;
  return counts;
}

/** Replaces the checks of `fresh` in `previous`, keeping the rest and the technical detail. */
export function mergeReports(previous: Row | undefined, fresh: Row): Row {
  if (!previous || !Array.isArray(previous.items)) return fresh;
  const replaced = new Set((fresh.items || []).map((item: Row) => item.id));
  const items = [
    ...previous.items.filter((item: Row) => !replaced.has(item.id)),
    ...(fresh.items || []),
  ];
  const order = (item: Row) => diagnosticCheckIds.indexOf(item.id);
  items.sort((a: Row, b: Row) => order(a) - order(b));
  const technical: Row = { ...(fresh.technical || previous.technical || {}) };
  // Checks answer at different moments; the tables keep the order of the default view and
  // the steps of one check stay together, in the order they were taken.
  const position = (entry: Row) => diagnosticCheckIds.indexOf(entry.check);
  for (const part of ["tests", "errors", "log"])
    technical[part] = [
      ...((previous.technical?.[part] || []) as Row[]).filter(
        (entry) => !replaced.has(entry.check),
      ),
      ...((fresh.technical?.[part] || []) as Row[]),
    ].sort((a: Row, b: Row) => position(a) - position(b));
  return { ...previous, ...fresh, items, technical };
}

/**
 * The part of a report that is about the given checks. A view that asked for several checks
 * at different moments applies only the answers nobody has asked for again since.
 */
export function keepChecks(report: Row, ids: string[]): Row {
  const wanted = (entry: Row) => ids.includes(entry?.check ?? entry?.id);
  const technical: Row = { ...(report.technical || {}) };
  for (const part of ["tests", "errors", "log"])
    technical[part] = ((report.technical?.[part] || []) as Row[]).filter(
      wanted,
    );
  return {
    ...report,
    items: ((report.items || []) as Row[]).filter(wanted),
    technical,
  };
}

/* --------------------------------------------------------------------------- redaction */

/**
 * Masks text shaped like a credential (`sk-…`, `Bearer …`, `key=…`). Core already cleans
 * what it returns; this covers what reaches the view from elsewhere (agent state, errors).
 */
export function scrubSecrets(value: string): string {
  return value
    .replace(/(^|[^A-Za-z0-9])sk-[A-Za-z0-9_.*-]{8,}/gi, "$1sk-***")
    .replace(
      /(^|[^A-Za-z0-9])(bearer|deepl-auth-key) [^\s"',;]{8,}/gi,
      "$1$2 ***",
    )
    .replace(
      /(^|[^A-Za-z0-9])(client_secret|refresh_token|access_token|signature|password|api_key|api-key|app_key|apikey|appkey|passwd|secret|token|auth|sign|key|sig)=[^\s&"',;)#]+/gi,
      "$1$2=***",
    );
}
function scrubDeep(value: unknown): unknown {
  if (typeof value === "string") return scrubSecrets(value);
  if (Array.isArray(value)) return value.map(scrubDeep);
  if (value && typeof value === "object")
    return Object.fromEntries(
      Object.entries(value as Row).map(([name, field]) => [
        name,
        scrubDeep(field),
      ]),
    );
  return value;
}
/**
 * Removes Windows user names from paths, in either slash style and as paths appear inside
 * JSON text: the user's own profile directory becomes `%USERPROFILE%`, and the name in any
 * other `X:\Users\<name>` path is masked.
 */
export function redactUserPaths(value: string, userProfile: unknown): string {
  const profile = text(userProfile).replace(/[\\/]+$/, "");
  let out = value;
  if (profile.length >= 4) {
    const escape = (source: string) =>
      source.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const pattern = profile
      .split(/[\\/]+/)
      .map(escape)
      .join("(?:\\\\\\\\|\\\\|/)");
    // The directory itself, not another one whose name merely starts the same way.
    out = out.replace(
      new RegExp(`${pattern}(?=$|[\\\\/"'\\s;,)<>|，。；：（）、])`, "gi"),
      "%USERPROFILE%",
    );
  }
  // Whatever user directory is left: another account, or the profile is not known. A name
  // may contain spaces, so everything up to the next separator, quote or line end is masked.
  return out.replace(/([A-Za-z]:[\\/]+Users[\\/]+)[^\\/"'\r\n<>|]+/gi, "$1***");
}

/* --------------------------------------------------------------------------- technical */

export type TechnicalView = {
  versions: DiagnosticFact[];
  environment: DiagnosticFact[];
  tests: { check: string; status: string; code: string; elapsed: string }[];
  /** Every check that is not verified: failed, partial or not run. */
  errors: {
    check: string;
    status: string;
    code: string;
    stage: string;
    detail: string;
  }[];
  log: string[];
  /** Everything above as JSON, already cleaned of credentials. */
  raw: string;
};
function checkTitle(id: unknown): string {
  return own(diagnosticTitles, id) || text(id);
}
function show(value: unknown): string {
  if (value === null || value === undefined || value === "") return "";
  return typeof value === "string" ? value : JSON.stringify(value);
}
/** The folded technical view: versions, environment, test results, error codes, step log. */
export function technicalView(
  report: Row | undefined,
  agent: AgentObservation,
  inference: InferenceResult | undefined,
  application: { version?: string },
): TechnicalView {
  const technical: Row = report?.technical || {};
  const versions: Row = technical.versions || {};
  const environment: Row = technical.environment || {};
  const proxy: Row = environment.proxy || {};
  const zoteroItem = (report?.items || []).find(
    (item: Row) => item.id === "zotero",
  );
  const tests: Row[] = Array.isArray(technical.tests) ? technical.tests : [];
  const errors: Row[] = Array.isArray(technical.errors) ? technical.errors : [];
  const agentError =
    !agent.connected || !agent.inferenceReady
      ? [
          {
            check: "Agent 连接",
            // Not connected is "not run"; connected and unable to answer is a failure.
            status:
              diagnosticStatusLabels[agent.connected ? "failed" : "not-run"],
            code: !agent.available
              ? "agent-state-unavailable"
              : !agent.connected
                ? "agent-disconnected"
                : `agent-not-ready:${agent.authStatus}`,
            stage: !agent.connected ? "connect" : "authentication",
            detail: agent.problem,
          },
        ]
      : inference && inference.status === "failed"
        ? [
            {
              check: "Agent 连接",
              status: diagnosticStatusLabels.failed,
              code: `${inference.code}:${inference.category}`,
              stage: "inference",
              detail: inference.message,
            },
          ]
        : [];
  const view = {
    versions: [
      ...fact("应用", application.version),
      ...fact("Core", versions.core),
      ...fact("数据库结构", versions.schemaVersion),
      ...fact("索引规则", versions.indexRevision),
      ...fact("SQLite", versions.sqlite),
      ...fact("Zotero", zoteroItem?.facts?.version),
      ...fact("Zotero API", zoteroItem?.facts?.apiVersion),
      ...fact("Agent 程序", agent.commandVersion),
    ],
    environment: [
      ...fact(
        "系统",
        [environment.os, environment.arch].filter(Boolean).join(" / "),
      ),
      ...fact("数据目录", environment.dataRoot),
      ...fact("程序", environment.executable),
      ...fact("密钥保存位置", environment.secretStorage),
      ...fact("Zotero 地址", environment.zoteroAddress),
      // Without a report nothing is known, so nothing is stated.
      ...(report?.technical
        ? [
            ...fact(
              "自动发现 Zotero 目录",
              environment.zoteroProfileDiscovery === false ? "关闭" : "开启",
            ),
            ...fact("HTTP 代理", show(proxy.http) || "未设置"),
            ...fact("HTTPS 代理", show(proxy.https) || "未设置"),
          ]
        : []),
      ...fact("TLS", environment.tls),
      ...fact(
        "Agent 连接",
        agent.connected
          ? `${agentModeLabel(agent)} · ${agent.adapter} · ${agent.authStatus}`
          : "未连接",
      ),
      ...fact("Agent 程序路径", agent.commandPath),
      ...fact("Codex 用户目录", agent.codexHome),
    ],
    tests: [
      ...tests.map((entry) => ({
        check: checkTitle(entry.check),
        status: diagnosticStatusLabels[statusOf(entry.status)],
        code: text(entry.code),
        elapsed: formatDuration(entry.elapsedMs),
      })),
      ...(inference
        ? [
            {
              check: "测试推理（Agent）",
              status: diagnosticStatusLabels[inference.status],
              code: inference.code,
              elapsed: formatDuration(inference.elapsedMs),
            },
          ]
        : []),
    ],
    errors: [
      ...errors.map((entry) => ({
        check: checkTitle(entry.check),
        status: diagnosticStatusLabels[statusOf(entry.status)],
        code: text(entry.code),
        stage: text(entry.stage),
        detail: show(entry.detail),
      })),
      ...agentError,
    ],
    log: (Array.isArray(technical.log) ? technical.log : []).map(
      (step: Row) =>
        `+${String(number(step.atMs)).padStart(5, " ")} ms  ${step.ok === true ? "成功" : "未通过"}  ${text(step.check)}/${text(step.stage)}  ${show(step.detail)}`,
    ),
  };
  const cleaned = scrubDeep({
    ...view,
    report: report || null,
    agent,
    inference: inference || null,
  }) as Row;
  return {
    versions: cleaned.versions,
    environment: cleaned.environment,
    tests: cleaned.tests,
    errors: cleaned.errors,
    log: cleaned.log,
    raw: JSON.stringify(
      {
        application,
        report: cleaned.report,
        agent: cleaned.agent,
        inference: cleaned.inference,
      },
      null,
      2,
    ),
  };
}

/**
 * The technical view with the user's profile directory (and with it the Windows user name)
 * replaced by `%USERPROFILE%`. Used for what is shown folded away and for what is copied.
 */
export function redactTechnical(
  view: TechnicalView,
  userProfile: unknown,
): TechnicalView {
  const clean = (value: string) => redactUserPaths(value, userProfile);
  const rows = (list: DiagnosticFact[]) =>
    list.map((row) => ({ ...row, value: clean(row.value) }));
  return {
    versions: rows(view.versions),
    environment: rows(view.environment),
    tests: view.tests,
    errors: view.errors.map((error) => ({
      ...error,
      detail: clean(error.detail),
    })),
    log: view.log.map(clean),
    raw: clean(view.raw),
  };
}

/**
 * The report as text for the clipboard. Credentials are always removed; the user's profile
 * directory is replaced unless the user asks to keep full paths.
 */
export function exportDiagnostics(
  views: DiagnosticView[],
  technical: TechnicalView,
  options: {
    generatedAt?: string;
    redactPaths: boolean;
    userProfile?: unknown;
  },
): string {
  const lines = [
    `Research Workbench 诊断报告${options.generatedAt ? `（${formatTime(options.generatedAt)}）` : ""}`,
    "",
  ];
  for (const view of views) {
    lines.push(`[${view.statusLabel}] ${view.title}：${view.headline}`);
    lines.push(`  ${view.explanation}`);
    for (const route of view.routes || [])
      lines.push(
        `  - ${route.label}：[${diagnosticStatusLabels[route.status]}] ${route.summary}`,
      );
    if (view.causes.length) lines.push(`  可能原因：${view.causes.join(" ")}`);
    if (view.fixes.length)
      lines.push(`  修复办法：${view.fixes.map((fix) => fix.text).join(" ")}`);
  }
  lines.push("", "—— 技术信息 ——");
  for (const row of [...technical.versions, ...technical.environment])
    lines.push(`${row.label}：${row.value}`);
  for (const error of technical.errors)
    lines.push(
      `[${error.status}] ${error.check}：${error.code}（阶段 ${error.stage || "未知"}）${error.detail ? ` ${error.detail}` : ""}`,
    );
  lines.push("", ...technical.log, "", technical.raw);
  const cleaned = scrubSecrets(lines.join("\n"));
  return options.redactPaths
    ? redactUserPaths(cleaned, options.userProfile)
    : cleaned;
}

/* ----------------------------------------------------------------------- session store */

const sessionInference = new Map<string, InferenceResult>();
/**
 * Keeps the inference test of this session so that leaving the page does not lose it (and
 * the user does not have to spend quota again just to see the same answer). It is never
 * written anywhere, and it is dropped as soon as the agent connects or disconnects.
 */
export function rememberInference(
  workspaceId: string,
  result: InferenceResult | undefined,
): void {
  if (result) sessionInference.set(workspaceId, result);
  else sessionInference.delete(workspaceId);
}
export function recallInference(
  workspaceId: string,
): InferenceResult | undefined {
  return sessionInference.get(workspaceId);
}
/** A connection was opened or closed: what an earlier connection answered proves nothing. */
export function forgetInference(): void {
  sessionInference.clear();
}

/** The fixed question of the inference test. It carries no user data. */
export const inferencePrompt =
  "这是一次连接测试。请只回复“已就绪”三个字，不要调用任何工具。";
export const inferencePurpose = "连接诊断 · 测试推理";

/* ------------------------------------------------------------------------------ tickets */

/**
 * One ticket per check. Several checks can be asked for at different moments (all of them
 * when the page opens, one of them again when the user retries it); an answer is applied to
 * a check only while nobody has asked for that check again.
 */
export function checkTickets() {
  const latest = new Map<string, number>();
  let counter = 0;
  return {
    /** Takes a new ticket for each of these checks. */
    begin(ids: string[]): Map<string, number> {
      const taken = new Map<string, number>();
      for (const id of ids) {
        counter += 1;
        latest.set(id, counter);
        taken.set(id, counter);
      }
      return taken;
    },
    /** The checks of a request whose ticket is still the latest one. */
    stillCurrent(taken: Map<string, number>): string[] {
      return [...taken]
        .filter(([id, ticket]) => latest.get(id) === ticket)
        .map(([id]) => id);
    },
    /** Invalidates every outstanding ticket, e.g. when the view unmounts. */
    cancel(): void {
      for (const id of latest.keys()) {
        counter += 1;
        latest.set(id, counter);
      }
    },
  };
}
