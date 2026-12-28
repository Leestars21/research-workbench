/**
 * Connection diagnostics: from the facts Core reports to what the user reads. Core decides
 * the status of each check and names the situation with a `code`; this module chooses the
 * wording, the likely causes and the repair steps for that code and never raises a status.
 *
 * The "AI 模型连接" item also needs the agent connection, which only the desktop shell can
 * see; it is composed in `diagnostics-report.ts`.
 *
 * No React and no Tauri imports: `tests/diagnostics-*.test.mjs` import this file directly.
 */
import type { Row } from "../../shared/api";
import type { SettingsCategory } from "../../shared/contracts.ts";
import { formatCount, formatTime, own } from "./format.ts";
import { failureLabels } from "./provider-model.ts";

export type DiagnosticStatus = "verified" | "partial" | "not-run" | "failed";
export const diagnosticStatusLabels: Record<DiagnosticStatus, string> = {
  verified: "已验证",
  partial: "部分成功",
  "not-run": "未执行",
  failed: "失败",
};
/** What each status claims. Shown as the legend of the default view. */
export const diagnosticStatusNotes: Record<DiagnosticStatus, string> = {
  verified: "这一项刚刚被实际使用过并得到了真实结果。",
  partial: "一部分实际可用，另一部分不可用。",
  "not-run":
    "还没有可验证的对象，或需要你点击才会进行的测试尚未进行：既不算成功也不算失败。",
  failed: "检查过了，目前不可用，或配置明确有误。",
};

export const diagnosticCheckIds = [
  "zotero",
  "attachments",
  "mineru",
  "models",
  "translate",
  "index",
  "database",
  "paths",
] as const;
export type DiagnosticCheckId = (typeof diagnosticCheckIds)[number];
export const diagnosticTitles: Record<DiagnosticCheckId, string> = {
  zotero: "Zotero 连接",
  attachments: "附件可读取",
  mineru: "MinerU 缓存",
  models: "AI 模型连接",
  translate: "翻译服务",
  index: "文献索引",
  database: "数据库",
  paths: "工作区路径",
};

/** Something the interface can do when the user clicks a repair step. */
export type FixAction =
  | { kind: "settings"; category: SettingsCategory; section?: string }
  /** Runs this check again. */
  | { kind: "retry" }
  /** Re-reads the MinerU cache directories, then runs the check again. */
  | { kind: "rescan" }
  /** Opens the agent panel, where connecting and signing in happen. */
  | { kind: "agent" }
  /** One real question to the connected agent. Spends the user's plan: asks first. */
  | { kind: "test-inference" }
  /** One real request to an API service. May spend quota: asks first. */
  | { kind: "test-service"; serviceId: string; serviceName: string }
  /** Rebuilds the search indexes from the stored passages: asks first. */
  | { kind: "repair-index" }
  | { kind: "help"; topic: string };
export type Fix = { text: string; action?: FixAction; actionLabel?: string };
export type DiagnosticFact = { label: string; value: string };
/** One way to reach a model, inside the "AI 模型连接" item. */
export type DiagnosticRoute = {
  id: string;
  label: string;
  status: DiagnosticStatus;
  summary: string;
  fix?: Fix;
};
export type DiagnosticView = {
  id: DiagnosticCheckId;
  title: string;
  status: DiagnosticStatus;
  statusLabel: string;
  /** The state in the item's own words, e.g. 可用 / 不匹配 / 未发现. */
  headline: string;
  explanation: string;
  causes: string[];
  fixes: Fix[];
  facts: DiagnosticFact[];
  /** Advice that does not change the status. */
  hints: string[];
  routes?: DiagnosticRoute[];
  retry: FixAction;
  retryLabel: string;
  code: string;
};

const toSettings = (
  category: SettingsCategory,
  text: string,
  actionLabel: string,
  section?: string,
): Fix => ({
  text,
  action: { kind: "settings", category, section },
  actionLabel,
});
const retry = (text: string, actionLabel = "重试"): Fix => ({
  text,
  action: { kind: "retry" },
  actionLabel,
});

function number(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) ? value : 0;
}
function text(value: unknown): string {
  return typeof value === "string" ? value : "";
}
function statusOf(value: unknown): DiagnosticStatus {
  return value === "verified" ||
    value === "partial" ||
    value === "not-run" ||
    value === "failed"
    ? value
    : "not-run";
}

type Draft = {
  headline: string;
  explanation: string;
  causes?: string[];
  fixes?: Fix[];
  facts?: DiagnosticFact[];
  hints?: string[];
  retry?: FixAction;
  retryLabel?: string;
};
function fact(label: string, value: unknown): DiagnosticFact[] {
  const shown = typeof value === "number" ? String(value) : text(value).trim();
  return shown ? [{ label, value: shown }] : [];
}

/* ------------------------------------------------------------------------------ zotero */

function zotero(code: string, facts: Row): Draft {
  const cached = number(facts.cachedPapers);
  const offline = cached
    ? `已缓存的 ${cached} 篇文献仍可查看，但读不到新的文献、附件和笔记。`
    : "工作站里还没有缓存的文献。";
  const address = text(facts.endpoint) || "http://127.0.0.1:23119";
  const common = [
    ...fact("地址", facts.endpoint),
    ...fact("Zotero 版本", facts.version),
  ];
  const openLibrary = toSettings(
    "library",
    "检查“文献库与 Zotero”中的 Local API 地址（默认 http://127.0.0.1:23119）。",
    "打开文献库设置",
  );
  switch (code) {
    case "connected": {
      const unbound = facts.binding?.status === "unbound";
      return {
        headline: "已连接",
        explanation: `已从 Zotero${facts.version ? ` ${facts.version}` : ""} 的本地接口实际读到文献数据（文献库共 ${formatCount(facts.topLevelItems)} 条顶层条目）。工作站只读取，不修改 Zotero。`,
        facts: [
          ...common,
          ...fact("顶层条目", formatCount(facts.topLevelItems)),
          ...fact(
            "文献库绑定",
            unbound ? "尚未绑定（首次读取文献时绑定）" : "已绑定，同一文献库",
          ),
        ],
      };
    }
    case "identity-unconfirmed":
      return {
        headline: "已连接，文献库未确认",
        explanation:
          "已读到文献数据，但无法确认它就是此工作区绑定的那个文献库。",
        causes: [
          "当前 Zotero 没有提供实例标识，工作站也没有找到它的数据目录。",
          "工作区是在另一台电脑或另一个 Zotero 配置下绑定的。",
        ],
        fixes: [
          toSettings(
            "library",
            "在“文献库与 Zotero”中指定 Zotero 数据目录，然后重试。",
            "打开文献库设置",
          ),
          retry("确认当前打开的是原来的 Zotero 配置后重试。"),
        ],
        facts: common,
      };
    case "offline":
      return {
        headline: "未连接",
        explanation: `无法连接本机 Zotero（${address} 没有应答）。${offline}`,
        causes: [
          "Zotero 没有启动。",
          "Zotero 使用的端口与设置里填写的地址不同。",
          "安全软件拦截了本机回环连接。",
        ],
        fixes: [retry("启动 Zotero，等它完全打开后重试。"), openLibrary],
        facts: common,
      };
    case "timeout":
      return {
        headline: "连接超时",
        explanation: `连接本机 Zotero 超时：${address} 在 3 秒内没有返回。${offline}`,
        causes: [
          "Zotero 正在启动或正在同步，暂时没有响应。",
          "这个端口被另一个程序占用。",
        ],
        fixes: [retry("等 Zotero 空闲后重试。"), openLibrary],
        facts: common,
      };
    case "invalid-address":
      return {
        headline: "地址无效",
        explanation:
          "设置里的 Zotero 地址不是本机回环地址，工作站没有发出任何请求。",
        causes: [
          "地址不是 127.0.0.1 / localhost，或者带有用户名、密码。工作站只连接本机的 Zotero。",
        ],
        fixes: [
          toSettings(
            "library",
            "把 Local API 地址改回 http://127.0.0.1:23119。",
            "打开文献库设置",
          ),
        ],
        facts: fact("说明", facts.message),
      };
    case "local-api-disabled":
      return {
        headline: "本地 API 未开启",
        explanation:
          "Zotero 已启动，但它的本地 API 没有开启（HTTP 403），读不到文献数据。",
        causes: ["Zotero 设置中没有允许本机的其他程序访问。"],
        fixes: [
          retry(
            "在 Zotero 的“设置 → 高级”中勾选“允许此计算机上的其他应用程序与 Zotero 通讯”，然后重试。",
          ),
        ],
        facts: common,
      };
    case "library-mismatch":
      return {
        headline: "不是绑定的文献库",
        explanation:
          "当前打开的 Zotero 不是此工作区绑定的文献库。为避免附件、解析缓存和证据错配，工作站已停止从它读取；此前缓存的内容仍可查看。",
        causes: [
          "切换了 Zotero 的配置文件或账号。",
          "换用了另一台电脑上的 Zotero 数据。",
        ],
        fixes: [
          retry("切换回原来的 Zotero 后重试。"),
          toSettings(
            "library",
            "确实要改用当前文献库：在“文献库与 Zotero”中确认改绑。已有的附件映射与索引需要重新核对。",
            "打开文献库设置",
          ),
          toSettings(
            "mineru",
            "或者为另一个文献库新建独立的工作区。",
            "打开工作区设置",
            "data",
          ),
        ],
        facts: [
          ...common,
          ...fact("已绑定", facts.binding?.bound?.identity),
          ...fact("当前连接", facts.binding?.current?.identity),
        ],
      };
    default:
      return {
        headline: "本地 API 不可用",
        explanation: `Zotero 的端口有应答，但本地 API ${facts.httpStatus ? `返回了 HTTP ${facts.httpStatus}` : "没有返回文献数据"}。${offline}`,
        causes: [
          "Zotero 版本过旧，不提供本地 API（需要 Zotero 7 或更新版本）。",
          "在这个端口上应答的不是 Zotero。",
        ],
        fixes: [retry("更新或重启 Zotero 后重试。"), openLibrary],
        facts: common,
      };
  }
}

/* ------------------------------------------------------------------------- attachments */

function attachments(code: string, facts: Row): Draft {
  const known = number(facts.known);
  const readable = number(facts.readable);
  const missing = number(facts.missing);
  const unresolved = number(facts.unresolved);
  const cloud = number(facts.cloudOnly);
  const broken = number(facts.unreadable);
  const skipped = number(facts.notChecked);
  const counts: DiagnosticFact[] = known
    ? [
        ...fact("已知 PDF 附件", known),
        ...fact("实际读到文件头", readable),
        ...(missing ? fact("记录位置找不到文件", missing) : []),
        ...(unresolved ? fact("尚未确定文件位置", unresolved) : []),
        ...(cloud ? fact("仅在云端", cloud) : []),
        ...(broken ? fact("无法读取", broken) : []),
        ...(skipped ? fact("本次未检查", skipped) : []),
      ]
    : [];
  const examples = (Array.isArray(facts.problems) ? facts.problems : [])
    .slice(0, 3)
    .map(
      (problem: Row) => text(problem.filename) || text(problem.attachmentKey),
    )
    .filter(Boolean);
  if (examples.length)
    counts.push({ label: "有问题的文件（部分）", value: examples.join("；") });
  const dataDirectory = toSettings(
    "library",
    "在“文献库与 Zotero”中指定 Zotero 数据目录（通常是用户目录下的 Zotero 文件夹）。",
    "打开文献库设置",
  );
  const scope = "只检查工作站读取过附件列表的文献；没有打开过的文献不在其中。";
  switch (code) {
    case "all-readable":
      return {
        headline: "可读取",
        explanation: `工作站已知的 ${known} 个 PDF 附件全部实际打开，并读到了 PDF 文件头。`,
        facts: counts,
        hints: [scope],
      };
    case "no-attachments-known":
      return {
        headline: "尚无可检查的附件",
        explanation:
          "工作站还没有读取过任何文献的附件列表，所以没有文件可以打开验证。",
        causes:
          facts.dataDirFound === false
            ? [
                "另外，没有找到 Zotero 数据目录：存储在 Zotero 中的附件将无法定位。",
              ]
            : [],
        fixes: [
          retry("在文献库打开一篇文献的详情页，然后重试。"),
          ...(facts.dataDirFound === false ? [dataDirectory] : []),
        ],
      };
    case "partially-checked":
      return {
        headline: "部分已检查",
        explanation: `已实际读取 ${readable} 个 PDF 附件；另有 ${skipped} 个因单次检查的数量或时间上限没有打开。`,
        fixes: [retry("再次检查。")],
        facts: counts,
      };
    case "some-unreadable": {
      const causes: string[] = [];
      const fixes: Fix[] = [];
      if (missing) {
        causes.push(
          "附件没有下载到本机（Zotero 按需同步），或文件已被移动、删除。",
        );
        fixes.push(
          retry("在 Zotero 中打开这些条目，下载或重新定位附件，然后重试。"),
        );
      }
      if (unresolved) {
        causes.push("工作站尚未取得这些附件的实际文件位置。");
        fixes.push(
          retry("保持 Zotero 运行，打开相关文献详情重新读取附件位置，然后重试。"),
        );
      }
      if (cloud) {
        causes.push("文件位于网盘同步目录，本机只保留了云端占位符。");
        fixes.push({
          text: "在网盘客户端中把这些文件设为“始终保留在此设备上”。诊断不会为了检查而触发下载。",
        });
      }
      if (broken) {
        causes.push("文件已损坏、不是 PDF，或正被其他程序独占。");
        fixes.push(
          retry("关闭占用文件的程序，或在 Zotero 中替换该附件后重试。"),
        );
      }
      return {
        headline: "部分可读取",
        explanation: `${known} 个已知 PDF 附件中 ${readable} 个可以读取，${known - readable - skipped} 个读不到。`,
        causes,
        fixes,
        facts: counts,
        hints: [scope],
      };
    }
    case "data-dir-missing":
      return {
        headline: "找不到 Zotero 数据目录",
        explanation: `${known} 个已知 PDF 附件一个也读不到：没有找到 Zotero 数据目录，无法定位存储在 Zotero 中的文件。`,
        causes: [
          "Zotero 数据目录不在默认位置，且没有在设置中指定。",
          "关闭了“从 Zotero 配置自动发现目录”。",
        ],
        fixes: [dataDirectory],
        facts: counts,
      };
    default:
      return {
        headline: "无法读取",
        explanation: `${known} 个已知 PDF 附件一个也读不到。`,
        causes: [
          ...(missing ? ["记录的附件位置找不到文件，可能尚未下载或已移动。"] : []),
          ...(unresolved ? ["工作站尚未取得附件的实际文件位置。"] : []),
          ...(cloud ? ["文件在网盘中，本机只保留了云端占位符。"] : []),
          ...(broken ? ["文件无法读取，可能已损坏或被其他程序占用。"] : []),
        ],
        fixes: [
          ...(unresolved ? [retry("保持 Zotero 运行，打开文献详情重新读取附件位置，然后重试。")] : []),
          ...(missing ? [retry("在 Zotero 中下载或重新定位附件后重试。")] : []),
          ...(number(facts.storageUnresolved) > 0 ? [dataDirectory] : []),
        ],
        facts: counts,
      };
  }
}

/* ------------------------------------------------------------------------------ mineru */

function mineru(code: string, facts: Row): Draft {
  const roots: Row = facts.roots || {};
  const caches = number(facts.caches);
  const known = number(facts.knownPdfAttachments);
  const sampled = number(facts.sampled);
  const usable = number(facts.sampledUsable);
  const unmapped = number(facts.unmappedCaches);
  const failed = (Array.isArray(facts.samples) ? facts.samples : []).find(
    (sample: Row) => sample.usable !== true,
  );
  const effective = Array.isArray(roots.effectiveRoots)
    ? roots.effectiveRoots.join("；")
    : "";
  const counts: DiagnosticFact[] = [
    ...fact("生效目录", effective),
    ...(caches ? fact("扫描到的缓存", caches) : []),
    ...(known
      ? fact(
          "已知附件中有缓存的",
          `${formatCount(facts.knownAttachmentsWithCache)} / ${known}`,
        )
      : []),
    ...(sampled ? fact("本次实际读取", `${usable} / ${sampled} 份成功`) : []),
  ];
  const openMineru = (message: string): Fix =>
    toSettings("mineru", message, "打开 MinerU 设置", "mineru");
  const rescan = (message: string): Fix => ({
    text: message,
    action: { kind: "rescan" },
    actionLabel: "重新扫描",
  });
  const base: Pick<Draft, "retry" | "retryLabel" | "facts"> = {
    retry: { kind: "rescan" },
    retryLabel: "重新扫描",
    facts: counts,
  };
  switch (code) {
    case "usable":
      return {
        ...base,
        headline: "可用",
        explanation: `本次实际读取并解析了 ${sampled} 份缓存，全部得到正文片段。共扫描到 ${caches} 份缓存；工作站已知的 ${known} 个 PDF 附件中有 ${formatCount(facts.knownAttachmentsWithCache)} 个找到了自己的缓存。`,
        hints: [
          "“可用”的依据是本次实际读取的这几份；其余缓存在使用时逐份验证，可在“MinerU 与科研数据”中对单篇文献验证。",
        ],
      };
    case "some-unreadable":
      return {
        ...base,
        headline: "部分可用",
        explanation: `本次读取的 ${sampled} 份缓存中 ${usable} 份可用，其余没有读出正文${failed ? `：${text(failed.message)}` : "。"}`,
        causes: [
          "Zotero 插件正在写入，或没有写完这份缓存。",
          "缓存目录缺少解析出的 Markdown，或内容为空。",
        ],
        fixes: [
          openMineru(
            "在“MinerU 与科研数据”中对相关文献“验证实际读取”，查看具体原因。",
          ),
          rescan("在 Zotero 插件中重新解析该附件，然后重新扫描。"),
        ],
      };
    case "unreadable":
      return {
        ...base,
        headline: "无法读取",
        explanation: `找到了属于已知附件的缓存，但本次读取的 ${sampled} 份都没有读出正文${failed ? `：${text(failed.message)}` : "。"}`,
        causes: [
          "缓存文件不完整或为空。",
          "缓存与当前附件不再对应（附件被替换或属于另一个文献库）。",
        ],
        fixes: [
          openMineru("在“MinerU 与科研数据”中查看每份缓存的检查结果。"),
          rescan("在 Zotero 插件中重新解析后重新扫描。"),
        ],
      };
    case "no-match":
      return {
        ...base,
        headline: "不匹配",
        explanation: `扫描到 ${caches} 份缓存，但没有一份属于工作站已知的 ${known} 个 PDF 附件。`,
        causes: [
          "这些文献还没有在 Zotero 插件中用 MinerU 解析。",
          "缓存目录属于另一个 Zotero 文献库。",
          ...(unmapped
            ? [
                `有 ${unmapped} 份旧缓存没有记录来源；工作站不会按目录名或文件名猜测它们属于谁。`,
              ]
            : []),
        ],
        fixes: [
          rescan("在 Zotero 插件中解析当前文献的 PDF，然后重新扫描。"),
          openMineru("检查缓存根目录是否选对。"),
          openMineru(
            "确认某份缓存属于某个附件时，可以在“MinerU 与科研数据”中手动映射。",
          ),
        ],
      };
    case "nothing-to-match":
      return {
        ...base,
        headline: "尚无法判断",
        explanation: `扫描到 ${caches} 份缓存，但工作站还没有读取过任何文献的附件，无法判断它们属于谁，也就没有实际读取。目录存在不等于缓存可用。`,
        fixes: [retry("在文献库打开一篇已用 MinerU 解析过的文献，然后重试。")],
      };
    case "no-caches":
      return {
        ...base,
        headline: "未发现",
        explanation: "缓存目录存在，但里面没有 MinerU 缓存。",
        causes: [
          "还没有在 Zotero 插件中解析过文献。",
          "选中的不是缓存的根目录（缓存在它的上一级或下一级）。",
        ],
        fixes: [
          rescan("在 Zotero 插件中完成一次解析，然后重新扫描。"),
          openMineru("检查缓存根目录。"),
        ],
      };
    case "root-not-found":
      return {
        ...base,
        headline: "未发现",
        explanation:
          "没有发现 MinerU 缓存目录。全文证据将只来自 PDF 文本层；不使用 MinerU 时可以忽略这一项。",
        causes: [
          "没有安装会生成 MinerU 缓存的 Zotero 插件，或尚未解析过文献。",
          "缓存保存在自动发现不到的位置。",
        ],
        fixes: [
          openMineru("在“MinerU 与科研数据”中手动指定缓存根目录。"),
          rescan("在 Zotero 插件中完成一次解析后重新扫描。"),
        ],
      };
    case "manual-root-invalid":
      return {
        ...base,
        headline: "路径无效",
        explanation:
          text(roots.message) ||
          "手动指定的 MinerU 缓存目录无效。没有自动改用其他目录。",
        causes: ["目录被移动、重命名，或所在的磁盘没有连接。"],
        fixes: [openMineru("修正手动目录，或清除手动设置以改用自动发现。")],
        facts: fact("手动目录", roots.manualPath),
      };
    default:
      return {
        ...base,
        headline: "无法扫描",
        explanation: `缓存目录无法读取${facts.message ? `：${text(facts.message)}` : "。"}`,
        causes: ["没有读取该目录的权限，或目录所在的磁盘暂时不可用。"],
        fixes: [
          rescan("确认目录可以在资源管理器中打开后重新扫描。"),
          openMineru("检查缓存根目录。"),
        ],
      };
  }
}

/* --------------------------------------------------------------------------- services */

/** Causes and repairs of a failed request, by the category Core assigned. */
function failureAdvice(
  category: string,
  service: Row,
): { causes: string[]; fixes: Fix[] } {
  const name = text(service.name) || text(service.id);
  const test: Fix = {
    text: "修正后重新发送一次测试请求。",
    action: {
      kind: "test-service",
      serviceId: text(service.id),
      serviceName: name,
    },
    actionLabel: "重新测试",
  };
  const openServices = (message: string): Fix =>
    toSettings("models", message, "打开 API 服务设置");
  switch (category) {
    case "auth":
      return {
        causes: [
          "密钥填错、已过期或已被撤销。",
          "密钥属于另一个账户、区域或套餐（例如 DeepL 免费版与专业版使用不同的地址）。",
        ],
        fixes: [
          openServices("在“AI 模型与 Agent”的“API 服务”中替换密钥。"),
          test,
        ],
      };
    case "quota":
      return {
        causes: ["免费额度或账户余额已用尽。", "请求过于频繁，被服务限流。"],
        fixes: [
          { text: "稍后再试，或在服务方的控制台查看用量。" },
          openServices("改用其他服务，或为 MyMemory 填写邮箱以提高每日额度。"),
          test,
        ],
      };
    case "config":
      return {
        causes: ["API 地址或模型名称填写有误。", "所选模型已下线。"],
        fixes: [openServices("检查 API 地址和默认模型。"), test],
      };
    case "timeout":
      return {
        causes: ["网络较慢或服务繁忙。", "超时时间设置得过短。"],
        fixes: [openServices("调大该服务的超时时间。"), test],
      };
    case "network":
      return {
        causes: ["网络不通，或访问该服务需要代理。", "防火墙拦截了连接。"],
        fixes: [{ text: "检查网络和系统代理设置。" }, test],
      };
    case "unsupported":
      return {
        causes: ["该服务不提供这项能力，或不支持这对语言。"],
        fixes: [openServices("换用提供这项能力的服务。")],
      };
    default:
      return {
        causes: ["服务端临时故障。"],
        fixes: [{ text: "稍后重试；持续失败时查看服务方的状态页。" }, test],
      };
  }
}
function serviceTest(service: Row): Fix {
  const name = text(service.name) || text(service.id);
  return {
    text: `向“${name}”发送一次真实的测试请求。`,
    action: {
      kind: "test-service",
      serviceId: text(service.id),
      serviceName: name,
    },
    actionLabel: "测试连接",
  };
}
function translate(code: string, facts: Row): Draft {
  const primary: Row = facts.primary || { id: facts.primaryId };
  const fallback: Row | undefined = facts.fallback || undefined;
  const name = text(primary.name) || text(primary.id) || text(facts.primaryId);
  const test: Row = primary.lastTest || {};
  const when = formatTime(test.testedAt);
  const details: DiagnosticFact[] = [
    ...fact("当前翻译服务", name),
    ...fact("服务地址", primary.host),
    ...(fallback
      ? fact("备用服务", text(fallback.name) || text(fallback.id))
      : []),
  ];
  const openTranslate = (message: string): Fix =>
    toSettings("translate", message, "打开翻译设置");
  const base: Pick<Draft, "facts" | "retry" | "retryLabel"> = {
    facts: details,
    retry: {
      kind: "test-service",
      serviceId: text(primary.id),
      serviceName: name,
    },
    retryLabel: "测试翻译服务",
  };
  const runTest = serviceTest(primary);
  switch (code) {
    case "tested-ok":
      return {
        ...base,
        headline: "可用",
        explanation: `翻译服务“${name}”在 ${when} 的真实请求中返回了译文。`,
        hints:
          fallback && fallback.state !== "verified"
            ? ["备用翻译服务还没有通过真实请求验证。"]
            : [],
      };
    case "test-stale":
      return {
        ...base,
        headline: "需要重新测试",
        explanation: `翻译服务“${name}”上次测试是在 ${when}，已超过 ${test.freshForHours || 24} 小时，不能代表现在的状态。`,
        fixes: [runTest],
      };
    case "test-failed": {
      const advice = failureAdvice(text(test.category), primary);
      return {
        ...base,
        headline: own(failureLabels, test.category) || "测试失败",
        explanation: `翻译服务“${name}”的测试请求失败：${text(test.message) || "原因未知"}`,
        causes: advice.causes,
        fixes: advice.fixes,
      };
    }
    case "not-configured": {
      const missing = Array.isArray(primary.missing) ? primary.missing : [];
      return {
        ...base,
        headline: "未配置完成",
        explanation: `所选翻译服务“${name}”还不能使用${missing.length ? `：缺少${missing.join("、")}` : ""}。`,
        causes: ["选择了需要密钥的服务，但还没有填写密钥或必填项。"],
        fixes: [
          toSettings(
            "models",
            "在“AI 模型与 Agent”的“API 服务”中补全该服务。",
            "打开 API 服务设置",
          ),
          openTranslate("或改用不需要密钥的 MyMemory。"),
        ],
        retry: { kind: "retry" },
        retryLabel: "重试",
      };
    }
    case "service-missing":
      return {
        ...base,
        headline: "服务不存在",
        explanation: `设置中选择的翻译服务（${text(facts.primaryId)}）不存在，可能已被删除。`,
        fixes: [openTranslate("重新选择翻译服务。")],
        retry: { kind: "retry" },
        retryLabel: "重试",
      };
    case "service-unsupported":
      return {
        ...base,
        headline: "不提供翻译",
        explanation: `所选服务“${name}”没有启用翻译能力。`,
        fixes: [
          openTranslate("换一个翻译服务。"),
          toSettings(
            "models",
            "或在“API 服务”中为它勾选“翻译”。",
            "打开 API 服务设置",
          ),
        ],
        retry: { kind: "retry" },
        retryLabel: "重试",
      };
    case "fallback-only": {
      const reason =
        primary.code === "incomplete"
          ? "尚未配置完成"
          : text(test.message) || "测试失败";
      const advice =
        primary.code === "incomplete"
          ? {
              causes: ["主翻译服务缺少密钥或必填项。"],
              fixes: [
                toSettings(
                  "models",
                  "在“API 服务”中补全主翻译服务。",
                  "打开 API 服务设置",
                ),
              ],
            }
          : failureAdvice(text(test.category), primary);
      return {
        ...base,
        headline: "仅备用服务可用",
        explanation: `主翻译服务“${name}”不可用（${reason}）；备用服务“${text(fallback?.name) || text(fallback?.id)}”已通过真实请求验证，翻译会改走备用服务。`,
        causes: advice.causes,
        fixes: advice.fixes,
      };
    }
    case "fallback-failed":
      return {
        ...base,
        headline: "备用服务失败",
        explanation: `主翻译服务“${name}”正常；备用服务“${text(fallback?.name) || text(fallback?.id)}”不可用，主服务出问题时将没有后备。`,
        causes: fallback
          ? failureAdvice(text(fallback.lastTest?.category), fallback).causes
          : [],
        fixes: fallback
          ? failureAdvice(text(fallback.lastTest?.category), fallback).fixes
          : [],
      };
    default:
      return {
        ...base,
        headline: "尚未测试",
        explanation: `翻译服务“${name}”已配置，但还没有发出过真实请求，无法确认它现在可用。`,
        fixes: [runTest],
      };
  }
}

/* ---------------------------------------------------------------- index, database, paths */

function index(code: string, facts: Row): Draft {
  const chunks = number(facts.chunks);
  const counts: DiagnosticFact[] = [
    ...fact("已索引文献", number(facts.indexedPapers)),
    ...fact("片段数", chunks),
    ...fact(
      "附件（MinerU / PDF 文本层）",
      `${number(facts.mineruIndexedAttachments)} / ${number(facts.pdfTextIndexedAttachments)}`,
    ),
    ...fact("最近建立索引", formatTime(facts.lastIndexedAt)),
  ];
  const rebuild = toSettings(
    "mineru",
    "对相关文献重新建立索引（会替换旧片段）。",
    "打开 MinerU 设置",
    "mineru",
  );
  switch (code) {
    case "searchable":
      return {
        headline: "可检索",
        explanation: `已为 ${number(facts.indexedPapers)} 篇文献建立全文索引，共 ${chunks} 个片段；用已入库片段中的词实际检索，${number(facts.searchProbes)} 次中命中 ${number(facts.searchHits)} 次。`,
        facts: counts,
      };
    case "no-index":
      return {
        headline: "尚未建立",
        explanation:
          "还没有建立全文索引。Agent 提问和证据检索目前只能使用文献的摘要。",
        fixes: [
          retry("在阅读器中打开一篇 PDF（会索引它的文本层），然后重试。"),
          toSettings(
            "mineru",
            "或对有 MinerU 缓存的文献建立索引。",
            "打开 MinerU 设置",
            "mineru",
          ),
        ],
      };
    case "legacy-chunks":
      return {
        headline: "可检索，有旧片段",
        explanation: `索引可以检索，但有 ${number(facts.legacyChunksWithoutAttachment)} 个旧版本留下的片段没有记录所属附件，不会用于按附件提问。`,
        causes: ["这些片段由早期版本建立，当时还不区分同一文献的多个 PDF。"],
        fixes: [rebuild],
        facts: counts,
      };
    case "stale-indexes":
      return {
        headline: "可检索，需重建",
        explanation: `索引可以检索，但有 ${number(facts.staleMineruIndexes)} 个附件的索引是按旧规则建立的。`,
        causes: ["升级后切分与归属规则有变化。"],
        fixes: [rebuild],
        facts: counts,
      };
    case "search-probe-failed":
      return {
        headline: "检索失效",
        explanation: `已入库 ${chunks} 个片段，但用其中的词检索不到它们：全文检索索引已损坏或不完整${facts.message ? `（${text(facts.message)}）` : ""}。`,
        causes: ["异常退出或恢复备份后，检索索引没有与片段同步。"],
        fixes: [
          {
            text: "重建全文检索索引。只重建检索用的索引，不修改已入库的原文片段和笔记。",
            action: { kind: "repair-index" },
            actionLabel: "重建检索索引",
          },
        ],
        facts: counts,
      };
    default:
      return {
        headline: "无法检查",
        explanation: "数据库正被占用，暂时无法检查索引。",
        fixes: [retry("稍后重试。")],
      };
  }
}

function database(code: string, facts: Row): Draft {
  const counts: Row = facts.counts || {};
  const details: DiagnosticFact[] = [
    ...fact("数据库文件", facts.path),
    ...fact(
      "文献 / 笔记",
      `${formatCount(counts.papers)} / ${formatCount(counts.notes)}`,
    ),
    ...fact("最近备份", text(facts.latestBackup) || "尚无备份"),
  ];
  const backups = toSettings(
    "mineru",
    "在“MinerU 与科研数据”的“科研数据与工作区”中查看备份。",
    "打开科研数据设置",
    "data",
  );
  switch (code) {
    case "ok":
      return {
        headline: "正常",
        explanation: `完整性检查通过，表结构齐全，写入事务可以打开（已回滚，没有留下数据）。共 ${formatCount(counts.papers)} 篇文献、${formatCount(counts.notes)} 条笔记。`,
        facts: details,
        hints: facts.latestBackup
          ? []
          : [
              "还没有备份。可以在“MinerU 与科研数据”的“科研数据与工作区”中立即备份。",
            ],
      };
    case "integrity-failed":
      return {
        headline: "完整性检查未通过",
        explanation: `数据库完整性检查未通过：${text(facts.integrity) || "原因未知"}`,
        causes: [
          "磁盘故障或异常断电。",
          "数据库位于网盘同步目录，被同步客户端改写。",
        ],
        fixes: [{ text: "先不要继续写入新的笔记和证据。" }, backups],
        facts: details,
      };
    case "schema-incomplete":
      return {
        headline: "结构不完整",
        explanation: `数据库缺少当前版本需要的表：${(Array.isArray(facts.missingTables) ? facts.missingTables : []).join("、")}。`,
        causes: ["数据库由更早的版本创建，升级没有完成。"],
        fixes: [
          { text: "重新启动工作站，启动时会先备份再补全结构。" },
          backups,
        ],
        facts: details,
      };
    case "not-writable":
      return {
        headline: "无法写入",
        explanation: `数据库可以读取，但无法写入${facts.message ? `：${text(facts.message)}` : "。"}`,
        causes: [
          "磁盘已满，或目录是只读的。",
          "另一个程序长时间占用了数据库。",
        ],
        fixes: [
          retry("关闭其他正在使用该工作区的程序后重试。"),
          toSettings(
            "mineru",
            "查看数据库所在的目录。",
            "打开科研数据设置",
            "data",
          ),
        ],
        facts: details,
      };
    default:
      return {
        headline: "无法检查",
        explanation: "数据库正被占用，暂时无法检查。",
        fixes: [retry("稍后重试。")],
      };
  }
}

const directoryLabels: Record<string, string> = {
  root: "工作区根目录",
  databaseDir: "数据库目录",
  vaultDir: "笔记 Vault",
  notesDir: "笔记目录",
  cacheDir: "论文与解析缓存",
  reportsDir: "报告与导出目录",
  backupsDir: "备份目录",
  logsDir: "日志目录",
};
function paths(code: string, facts: Row): Draft {
  const directories: Row[] = Array.isArray(facts.directories)
    ? facts.directories
    : [];
  const failing = directories.filter(
    (directory) => directory.writable !== true,
  );
  const names = failing
    .map(
      (directory) =>
        `${own(directoryLabels, directory.id) || text(directory.id)}（${text(directory.error) || "不可写"}）`,
    )
    .join("；");
  const details: DiagnosticFact[] = [
    ...fact("工作区", facts.workspace?.path),
    ...failing.map((directory) => ({
      label: own(directoryLabels, directory.id) || text(directory.id),
      value: text(directory.path),
    })),
  ];
  const open = toSettings(
    "mineru",
    "在“MinerU 与科研数据”的“科研数据与工作区”中查看各目录的位置。",
    "打开科研数据设置",
    "data",
  );
  const hints = facts.synchronisedFolder
    ? [
        `数据库位于 ${text(facts.synchronisedFolder)} 同步目录内。同步客户端可能在写入过程中改动数据库文件，建议把工作区放在不同步的本地目录。`,
      ]
    : [];
  switch (code) {
    case "writable":
      return {
        headline: "可写",
        explanation:
          "数据库、笔记、缓存、导出、备份和日志目录都实际创建并删除了检测文件。",
        facts: details,
        hints,
      };
    case "some-unwritable":
      return {
        headline: "部分目录不可写",
        explanation: `数据库和笔记目录正常，但这些目录不可写：${names}。对应的功能（导出报告、备份或缓存）会失败。`,
        causes: [
          "目录被删除、移动或替换成了文件。",
          "磁盘只读、已满或没有连接。",
        ],
        fixes: [retry("恢复这些目录后重试。"), open],
        facts: details,
        hints,
      };
    default:
      return {
        headline: "核心目录不可写",
        explanation: `这些目录不可写：${names}。笔记或数据库无法保存。`,
        causes: [
          "目录被删除或移动。",
          "磁盘只读、已满或没有连接。",
          "当前 Windows 用户没有写入权限。",
        ],
        fixes: [retry("恢复目录或权限后重试。"), open],
        facts: details,
        hints,
      };
  }
}

const presenters: Record<string, (code: string, facts: Row) => Draft> = {
  zotero,
  attachments,
  mineru,
  translate,
  index,
  database,
  paths,
};

function finish(
  id: DiagnosticCheckId,
  status: DiagnosticStatus,
  code: string,
  draft: Draft,
): DiagnosticView {
  return {
    id,
    title: diagnosticTitles[id],
    status,
    statusLabel: diagnosticStatusLabels[status],
    headline: draft.headline,
    explanation: draft.explanation,
    // A verified item needs no repair; anything else must say what to do next.
    causes: status === "verified" ? [] : draft.causes || [],
    fixes:
      status === "verified"
        ? []
        : draft.fixes?.length
          ? draft.fixes
          : [retry("重新检查。")],
    facts: draft.facts || [],
    hints: draft.hints || [],
    retry: draft.retry || { kind: "retry" },
    retryLabel: draft.retryLabel || "重试",
    code,
  };
}

/** A check that has not reported: never shown as passed. */
function pending(id: DiagnosticCheckId, problem?: string): DiagnosticView {
  return finish(
    id,
    problem ? "failed" : "not-run",
    problem ? "check-error" : "pending",
    {
      headline: problem ? "检查出错" : "尚未检查",
      explanation: problem
        ? `这一项没有检查成功：${problem}`
        : "这一项还没有检查。",
      fixes: [retry("运行检查。", "检查")],
      retryLabel: "检查",
    },
  );
}

/**
 * The status Core gives each code. Wording is only used when code and status agree, so
 * that a sentence can never say one thing while the status says another.
 */
const codeStatus: Record<string, Record<string, DiagnosticStatus>> = {
  zotero: {
    connected: "verified",
    "identity-unconfirmed": "partial",
    offline: "failed",
    timeout: "failed",
    "invalid-address": "failed",
    "local-api-disabled": "failed",
    "local-api-error": "failed",
    "local-api-unreachable": "failed",
    "unexpected-response": "failed",
    "library-mismatch": "failed",
  },
  attachments: {
    "all-readable": "verified",
    "no-attachments-known": "not-run",
    "partially-checked": "partial",
    "some-unreadable": "partial",
    "data-dir-missing": "failed",
    "none-readable": "failed",
  },
  mineru: {
    usable: "verified",
    "some-unreadable": "partial",
    unreadable: "failed",
    "no-match": "failed",
    "nothing-to-match": "not-run",
    "no-caches": "not-run",
    "root-not-found": "not-run",
    "manual-root-invalid": "failed",
    "scan-failed": "failed",
    "scan-error": "failed",
  },
  translate: {
    "tested-ok": "verified",
    "test-stale": "not-run",
    "not-tested": "not-run",
    "test-failed": "failed",
    "not-configured": "failed",
    "service-missing": "failed",
    "service-unsupported": "failed",
    "fallback-only": "partial",
    "fallback-failed": "partial",
  },
  index: {
    searchable: "verified",
    "no-index": "not-run",
    "legacy-chunks": "partial",
    "stale-indexes": "partial",
    "search-probe-failed": "failed",
  },
  database: {
    ok: "verified",
    "integrity-failed": "failed",
    "schema-incomplete": "failed",
    "not-writable": "failed",
  },
  paths: {
    writable: "verified",
    "some-unwritable": "partial",
    "essential-unwritable": "failed",
  },
};

/**
 * What the user reads for one check Core reported. The status is Core's and is never
 * raised; a result this version cannot explain is shown as reported, and never as verified.
 */
export function presentCheck(item: Row): DiagnosticView {
  const id = text(item?.id) as DiagnosticCheckId;
  const present = own(presenters, id);
  if (!present) throw new Error(`未知的诊断项 ${String(item?.id)}`);
  const status = statusOf(item.status);
  const code = text(item.code);
  if (code === "database-locked")
    return finish(id, status === "verified" ? "not-run" : status, code, {
      headline: "暂时无法检查",
      explanation: "数据库正被另一项操作占用，这一项暂时无法检查。",
      fixes: [retry("稍后重试。")],
    });
  if (own(codeStatus[id], code) !== status) {
    const shown = status === "verified" ? "not-run" : status;
    return finish(id, shown, code, {
      headline: diagnosticStatusLabels[shown],
      explanation: `检查返回了当前界面不能解释的结果（代码 ${code || "空"}，状态 ${String(item.status ?? "空")}），没有把它当作成功。详细信息见“高级技术诊断”。`,
      fixes: [retry("重新检查。")],
    });
  }
  return finish(id, status, code, present(code, item.facts || {}));
}

/* Shared with diagnostics-report.ts, which joins the agent connection to these checks. */
export {
  fact as factRow,
  failureAdvice,
  finish as finishView,
  number as asNumber,
  pending as pendingCheck,
  retry as retryFix,
  serviceTest as serviceTestFix,
  statusOf as asStatus,
  text as asText,
  toSettings as settingsFix,
};
