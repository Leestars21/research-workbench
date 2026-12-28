import { Button, Icon, StatusIndicator } from "../../shared/ui";
import type { Row } from "../../shared/api";
import {
  attachmentRows,
  choiceView,
  type AttachmentRow,
  type ValidationView,
} from "./detail-model";
import { Badge, Banner, Section } from "./detail-parts";

export type ValidationState =
  | { state: "running" }
  | { state: "done"; view: ValidationView }
  | { state: "error"; message: string };

export type AttachmentHandlers = {
  /** Opens exactly this attachment in the reader. */
  read(attachmentKey: string): void;
  reveal?(attachmentKey: string): void;
  /** Hands exactly this attachment to the agent panel. */
  ask(attachmentKey: string): void;
  setRole(attachmentKey: string, role: string): void;
  setPreferred(attachmentKey: string, preferred: boolean): void;
  setContextExcluded(attachmentKey: string, excluded: boolean): void;
  /** Checks existing cache provenance for this attachment, without a PDF parser. */
  validate(attachmentKey: string): void;
  selectParse?(attachmentKey: string, sourceAttachmentKey?: string, cacheDir?: string): void;
};

function Validation({ value }: { value: ValidationState }) {
  if (value.state === "running")
    return (
      <div className="lit-validation">
        <StatusIndicator status="loading" label="正在核验 PDF 正文与已有解析…" />
      </div>
    );
  if (value.state === "error")
    return (
      <div className="lit-validation">
        <Banner tone="danger" alert>
          验证未能完成：{value.message}
        </Banner>
      </div>
    );
  const { view } = value;
  return (
    <div className="lit-validation" aria-live="polite">
      <Banner tone={view.ok ? "ok" : view.pdfAvailable ? "muted" : "warn"}>
        <strong>{view.title}</strong>：{view.message}
        {view.verifiedLabel && <small> · 验证于 {view.verifiedLabel}</small>}
      </Banner>
      {view.sourceLabel && <p>本次核验文件：{view.sourceLabel}{view.parsedLabel ? ` · 解析于 ${view.parsedLabel}` : " · 解析时间未确认"}</p>}
      {view.versionLabel && <p className="lit-source-version">实际核验版本：{view.versionLabel}</p>}
      {!view.ok && !view.pdfAvailable && <p>可打开 PDF 检查文件，或同步带文字层的版本后重新核验；扫描件不会自动 OCR，也不会标为全文已读。</p>}
      {view.checks.length > 0 && (
        <details><summary>核验详情</summary>
        <ul className="lit-checks">
          {view.checks.map((check, index) => (
            <li key={index} data-ok={check.ok}>
              <Icon name={check.ok ? "check" : "warning"} size={13} />
              <span>
                <strong>{check.name}</strong>
                {check.ok ? "" : "（未通过）"}
                {check.detail && (
                  <span className="lit-check-detail">{check.detail}</span>
                )}
              </span>
            </li>
          ))}
        </ul>
        </details>
      )}
      {view.warnings.map((warning, index) => (
        <p key={index} className="lit-hint">
          {warning}
        </p>
      ))}
      {view.samples.length > 0 && (
        <details className="lit-samples">
          <summary>解析出的正文片段示例（{view.samples.length}）</summary>
          {view.samples.map((sample, index) => (
            <blockquote key={index}>
              {sample.where && <small>{sample.where}</small>}
              <p>{sample.excerpt}</p>
            </blockquote>
          ))}
        </details>
      )}
    </div>
  );
}

function AttachmentItem({
  row,
  roles,
  busy,
  validation,
  handlers,
  parses,
  selectedParse,
}: {
  row: AttachmentRow;
  roles: { id: string; label: string }[];
  busy: boolean;
  validation?: ValidationState;
  handlers: AttachmentHandlers;
  parses: Row[];
  selectedParse: string;
}) {
  const named = `“${row.name}”`;
  const selectedIndex = parses.findIndex(parse => (parse.cacheDir || parse.path) === selectedParse);
  // A validation run on this page is newer than the state the list was read with.
  const mineru =
    validation?.state === "done" ? validation.view.short : row.mineru;
  return (
    <li className={"lit-attachment" + (row.preferred ? " preferred" : "")}>
      <div className="lit-attachment-head">
        <div className="lit-attachment-name">
          <Icon name="file" size={16} />
          <strong title={row.filename || row.name}>{row.name}</strong>
          {row.preferred && <Badge tone="accent">首选</Badge>}
          <Badge>{row.typeLabel}</Badge>
          {!row.openable && <Badge tone={row.openTone}>{row.openLabel}</Badge>}
        </div>
        <div className="lit-attachment-actions">
          {row.available && handlers.reveal && <Button small onClick={() => handlers.reveal?.(row.key)}>在文件夹中显示</Button>}
          <Button
            small
            variant={row.preferred ? "primary" : "secondary"}
            icon="reading"
            disabled={!row.openable}
            title={row.openable ? `在阅读器中打开${named}` : row.openLabel}
            onClick={() => handlers.read(row.key)}
          >
            阅读
          </Button>
          <Button
            small
            icon="agent"
            disabled={!row.openable || row.contextExcluded}
            title={
              !row.openable
                ? row.openLabel
                : row.contextExcluded
                  ? "此附件已设为不参与 Agent 上下文"
                  : `只用${named}的内容询问 Agent`
            }
            onClick={() => handlers.ask(row.key)}
          >
            用此附件询问 Agent
          </Button>
        </div>
      </div>
      <dl className="lit-facts">
        <div>
          <dt>大小</dt>
          <dd>
            {row.sizeLabel}
            {row.pageCountLabel && ` · ${row.pageCountLabel}`}
          </dd>
        </div>
        <div>
          <dt>上次阅读</dt>
          <dd>
            {row.lastReadLabel}
            {row.changedSinceLastRead && (
              <Badge
                tone="warn"
                title="文件的大小或修改时间与上次阅读时不同。原有阅读位置、批注和证据来自旧版本，请重新核对。"
              >
                文件自上次阅读后已变化
              </Badge>
            )}
          </dd>
        </div>
        {row.filename && row.filename !== row.name && (
          <div className="wide">
            <dt>文件名</dt>
            <dd title={row.filename}>{row.filename}</dd>
          </div>
        )}
        {row.isPdf && (
          <div className="wide">
            <dt>正文与解析</dt>
            <dd>
              <Badge tone={mineru.tone}>{mineru.label}</Badge>
              {(validation?.state === "done" ? validation.view.parsedLabel : row.mineru.parsedLabel) && (
                <span> 解析于 {validation?.state === "done" ? validation.view.parsedLabel : row.mineru.parsedLabel}</span>
              )}
            </dd>
          </div>
        )}
        {row.tags.length > 0 && (
          <div className="wide">
            <dt>附件标签</dt>
            <dd>{row.tags.join("、")}</dd>
          </div>
        )}
      </dl>
      <div className="lit-attachment-settings">
        <label>
          <span>角色</span>
          <select
            aria-label={`${named}的角色`}
            value={row.role}
            disabled={busy}
            onChange={(event) => handlers.setRole(row.key, event.target.value)}
          >
            <option value="">未指定</option>
            {roles.map((role) => (
              <option key={role.id} value={role.id} disabled={role.id === "original" && !row.isPdf || role.id === "mineru" && row.isPdf}>
                {role.label}
              </option>
            ))}
          </select>
        </label>
        {row.isPdf && (
          <>
            <Button
              small
              aria-pressed={row.preferred}
              disabled={busy}
              title={
                row.preferred
                  ? "取消后，有多个 PDF 时阅读和询问前会先请你选择"
                  : "阅读和询问 Agent 时默认使用此附件"
              }
              onClick={() => handlers.setPreferred(row.key, !row.preferred)}
            >
              {row.preferred ? "取消首选" : "设为首选"}
            </Button>
            <label className="lit-check inline">
              <input
                type="checkbox"
                checked={!row.contextExcluded}
                disabled={busy}
                onChange={(event) =>
                  handlers.setContextExcluded(row.key, !event.target.checked)
                }
              />
              <span>参与 Agent 上下文</span>
            </label>
            <Button
              small
              variant="ghost"
              disabled={validation?.state === "running"}
              title="核验当前 PDF 文字与物理页码，并检查可选 MinerU 解析"
              onClick={() => handlers.validate(row.key)}
            >
              核验正文与解析
            </Button>
            {parses.length > 0 && <label><span>首选解析结果</span><select aria-label={`“${row.name}”的首选解析结果`} value={selectedIndex < 0 ? "" : selectedIndex} disabled={busy || validation?.state === "running"} onChange={event => { if (!event.target.value) return; const parse = parses[Number(event.target.value)]; if (parse) handlers.selectParse?.(row.key, parse.key, parse.cacheDir); }}><option value="">选择后核验当前 PDF</option>{parses.map((parse,index) => <option key={parse.key || parse.cacheDir} value={index}>{parse.title || parse.markdownFile || parse.cacheDir} · {parse.origin || "解析附件"}{parse.parsedAt ? ` · ${parse.parsedAt}` : " · 解析时间未确认"}</option>)}</select></label>}
          </>
        )}
        {busy && <StatusIndicator status="loading" label="正在保存…" />}
      </div>
      {validation && <Validation value={validation} />}
    </li>
  );
}

/** C: every attachment of the paper with its real state, and the user's choices about it. */
export function AttachmentSection({
  anchor,
  detail,
  busyKey,
  validations,
  handlers,
}: {
  anchor: string;
  detail: Row;
  /** Attachment whose settings are being saved. */
  busyKey?: string;
  validations: Record<string, ValidationState>;
  handlers: AttachmentHandlers;
}) {
  const list = attachmentRows(detail);
  const choice = choiceView(detail);
  const roles = (Array.isArray(detail.roles) ? detail.roles : []) as {
    id: string;
    label: string;
  }[];
  const pdfs = list.filter((row) => row.isPdf).length;
  return (
    <Section
      anchor={anchor}
      title="附件"
      count={list.length ? `${list.length} 个，其中 PDF ${pdfs} 个` : "无"}
    >
      {(choice.needsChoice || choice.mustRechoose) && <Banner tone={choice.tone} alert={choice.mustRechoose}>
        {choice.summary}
        {choice.missingPreferredKey && (
          <small> 原首选附件的 Key 为 {choice.missingPreferredKey}。</small>
        )}
      </Banner>}
      {detail.truncated === true && (
        <Banner tone="warn">
          这条文献的子条目超过工作站单次读取的上限，以下附件列表可能不完整。
        </Banner>
      )}
      {list.length ? (
        <ul className="lit-attachments">
          {list.map((row) => (
            <AttachmentItem
              key={row.key}
              row={row}
              roles={roles}
              busy={busyKey === row.key}
              validation={validations[row.key]}
              handlers={handlers}
              selectedParse={(detail.attachments || []).find((item:Row) => item.key === row.key)?.mineru?.cacheDir || ""}
              parses={[...(detail.attachments || []).filter((item:Row) => item.role === "mineru" && item.available), ...((detail.attachments || []).find((item:Row) => item.key === row.key)?.mineru?.candidates || [])]}
            />
          ))}
        </ul>
      ) : (
        <p className="lit-hint">
          Zotero 中这条文献没有附件。在 Zotero
          添加或同步附件后点击页面顶部的“刷新”。
        </p>
      )}
    </Section>
  );
}
