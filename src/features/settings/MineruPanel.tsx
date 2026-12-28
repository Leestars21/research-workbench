import { useEffect, useRef, useState } from "react";
import { call, entries, errorText, type Row } from "../../shared/api";
import { latestOnly } from "../../shared/contracts";
import { Button } from "../../shared/ui";
import {
  ConfirmDialog,
  FactList,
  Field,
  PathField,
  StatusBadge,
} from "./parts";
import { formatTime } from "./format";
import {
  attachmentCacheView,
  inspectStats,
  mappingConfirmation,
  mappingObstacle,
  probeView,
  rootsView,
  scanFailures,
  unmappedLabel,
  validationView,
} from "./mineru-model";

type Props = {
  /** The manual root as last saved (`mineruRoot`), until the first scan reports it. */
  manualRoot: string;
  /** The manual root was saved ("" when it was cleared). */
  onRootSaved: (value: string) => void;
  onError: (message: string) => void;
  onNotice: (message: string) => void;
  onHelp: (topic: string) => void;
};
type Pending =
  | {
      kind: "map";
      /** The paper the attachment belongs to, as selected when the user asked. */
      paperId: string;
      title: string;
      cache: Row;
      attachment: Row;
      /** The cache names this attachment under another paper (not an unlabelled cache). */
      declared: boolean;
    }
  | {
      kind: "unmap";
      paperId: string;
      attachmentKey: string;
      title: string;
      file: string;
    };

function attachmentName(attachment: Row): string {
  return String(
    attachment.filename || attachment.title || attachment.key || "",
  );
}

/**
 * MinerU cache roots, scan statistics, read verification of single attachments and the
 * mappings the user asserts. Which cache belongs to which attachment is decided by Core;
 * this view only shows that decision and passes on what the user confirms.
 */
export default function MineruPanel({
  manualRoot,
  onRootSaved,
  onError,
  onNotice,
  onHelp,
}: Props) {
  const [inspect, setInspect] = useState<Row>();
  const [inspectError, setInspectError] = useState("");
  const [scanning, setScanning] = useState(false);
  const [rootDraft, setRootDraft] = useState<string>();
  const [probe, setProbe] = useState<{ path: string; result: Row }>();
  const [rootBusy, setRootBusy] = useState(false);
  const [query, setQuery] = useState("");
  const [papers, setPapers] = useState<Row[]>([]);
  const [papersError, setPapersError] = useState("");
  const [paperId, setPaperId] = useState("");
  const [detail, setDetail] = useState<Row>();
  const [detailError, setDetailError] = useState("");
  const [detailLoading, setDetailLoading] = useState(false);
  const [target, setTarget] = useState("");
  /** Read verifications of this visit, by `paperId:attachmentKey`. */
  const [validations, setValidations] = useState<Record<string, Row>>({});
  const [working, setWorking] = useState("");
  const [pending, setPending] = useState<Pending>();
  const scanGuard = useRef(latestOnly());
  const paperGuard = useRef(latestOnly());
  const detailGuard = useRef(latestOnly());
  /** The paper selected right now; an operation that started earlier may finish later. */
  const currentPaper = useRef("");

  async function scan(rescan: boolean) {
    const ticket = scanGuard.current.next();
    setScanning(true);
    try {
      const result = await call("mineru.inspect", { rescan });
      if (!scanGuard.current.isCurrent(ticket)) return;
      setInspect(result);
      setInspectError("");
    } catch (e) {
      if (scanGuard.current.isCurrent(ticket)) setInspectError(errorText(e));
    } finally {
      if (scanGuard.current.isCurrent(ticket)) setScanning(false);
    }
  }
  async function loadDetail(id: string) {
    const ticket = detailGuard.current.next();
    setDetailError("");
    if (!id) {
      setDetail(undefined);
      setDetailLoading(false);
      return;
    }
    setDetailLoading(true);
    try {
      const result = await call("paper.detail", {
        paperId: id,
        refresh: false,
      });
      // Another paper may have been chosen while this one was loading.
      if (!detailGuard.current.isCurrent(ticket)) return;
      setDetail(result);
    } catch (e) {
      if (!detailGuard.current.isCurrent(ticket)) return;
      setDetail(undefined);
      setDetailError(errorText(e));
    } finally {
      if (detailGuard.current.isCurrent(ticket)) setDetailLoading(false);
    }
  }
  useEffect(() => {
    const guards = [scanGuard.current, paperGuard.current, detailGuard.current];
    void scan(false);
    return () => guards.forEach((guard) => guard.cancel());
    // Scanned once when the panel opens; later scans follow the user's actions.
  }, []);
  useEffect(() => {
    const ticket = paperGuard.current.next();
    const timer = setTimeout(() => {
      call("papers", { query: query.trim(), limit: 20 })
        .then((result) => {
          if (!paperGuard.current.isCurrent(ticket)) return;
          setPapers(entries(result));
          setPapersError("");
        })
        .catch((e) => {
          if (paperGuard.current.isCurrent(ticket))
            setPapersError(errorText(e));
        });
    }, 250);
    return () => clearTimeout(timer);
  }, [query]);

  const roots = rootsView(inspect?.roots);
  // The scan says which manual root is saved. Until it has answered (or failed, in which
  // case the value the settings centre last knew is used) the field is not editable, so
  // that an older value is never mistaken for the saved one.
  const rootKnown = Boolean(inspect) || Boolean(inspectError);
  const savedRoot = inspect ? roots.manualPath : manualRoot;
  const rootValue = rootDraft ?? savedRoot;
  const rootChanged = rootValue.trim() !== savedRoot.trim();
  const checked =
    probe && probe.path === rootValue.trim()
      ? probeView(probe.result)
      : undefined;
  const failures = scanFailures(inspect);
  const paperTitle = String(detail?.paper?.title || "");
  const pdfs: Row[] = (
    Array.isArray(detail?.attachments) ? detail.attachments : []
  ).filter((attachment: Row) => attachment.isPdf === true);
  const targetAttachment = pdfs.find((attachment) => attachment.key === target);
  const unmapped: Row[] = Array.isArray(inspect?.unmappedItems)
    ? inspect.unmappedItems
    : [];
  const mappings: Row[] = Array.isArray(inspect?.userMappingItems)
    ? inspect.userMappingItems
    : [];

  async function checkRoot() {
    const path = rootValue.trim();
    setRootBusy(true);
    try {
      setProbe({ path, result: await call("mineru.root.probe", { path }) });
    } catch (e) {
      onError("检查目录 · " + errorText(e));
    } finally {
      setRootBusy(false);
    }
  }
  async function saveRoot(value: string) {
    setRootBusy(true);
    try {
      if (value) {
        // An unusable directory is not saved: nothing else would be used in its place.
        const result = await call("mineru.root.probe", { path: value });
        setProbe({ path: value, result });
        if (result.usable !== true) return;
      }
      await call("settings.set", { key: "mineruRoot", value });
      onRootSaved(value);
      setRootDraft(undefined);
      setProbe(undefined);
      onNotice(
        value
          ? "已保存 MinerU 缓存根目录。现在只使用这个目录，自动发现的目录不再参与。"
          : "已清除手动目录，改用自动发现的缓存目录。",
      );
      await scan(true);
      if (currentPaper.current) await loadDetail(currentPaper.current);
    } catch (e) {
      onError("保存 MinerU 缓存目录 · " + errorText(e));
    } finally {
      setRootBusy(false);
    }
  }
  function choosePaper(id: string) {
    currentPaper.current = id;
    setPaperId(id);
    setTarget("");
    // The attachments of the previous paper must not be shown under the new one.
    setDetail(undefined);
    void loadDetail(id);
  }
  async function validate(attachmentKey: string) {
    const owner = paperId;
    setWorking(`validate:${attachmentKey}`);
    try {
      const result = await call("mineru.validate", {
        paperId: owner,
        attachmentKey,
      });
      setValidations((old) => ({
        ...old,
        [`${owner}:${attachmentKey}`]: result,
      }));
    } catch (e) {
      onError("验证实际读取 · " + errorText(e));
    } finally {
      setWorking("");
    }
  }
  async function buildIndex(attachmentKey: string) {
    const owner = paperId;
    setWorking(`index:${attachmentKey}`);
    try {
      const result = await call("mineru.index", {
        paperId: owner,
        attachmentKey,
      });
      onNotice(`已为该附件建立索引：${result.chunks} 个片段。`);
      const verified = await call("mineru.validate", {
        paperId: owner,
        attachmentKey,
      });
      setValidations((old) => ({
        ...old,
        [`${owner}:${attachmentKey}`]: verified,
      }));
      await scan(false);
      // Only the paper that is still selected is reloaded into the view.
      if (currentPaper.current === owner) await loadDetail(owner);
    } catch (e) {
      onError("建立索引 · " + errorText(e));
    } finally {
      setWorking("");
    }
  }
  async function confirmed(action: Pending) {
    setPending(undefined);
    setWorking(action.kind);
    try {
      if (action.kind === "map") {
        const owner = action.paperId;
        const key = String(action.attachment.key);
        const mapped = await call("mineru.map", {
          paperId: owner,
          attachmentKey: key,
          cacheDir: action.cache.cacheDir,
          confirmed: true,
        });
        // What was verified before the mapping no longer describes this attachment.
        setValidations(({ [`${owner}:${key}`]: _dropped, ...rest }) => rest);
        onNotice(
          "已记录手动映射。请对该附件“验证实际读取”，并核对内容确实来自这个附件。" +
            (mapped.previousIndexRemoved
              ? "此前通过另一份手动指定的缓存建立的索引片段已移除。"
              : ""),
        );
        await scan(false);
        if (currentPaper.current === owner) await loadDetail(owner);
      } else {
        const result = await call("mineru.map", {
          paperId: action.paperId,
          attachmentKey: action.attachmentKey,
          clear: true,
        });
        setValidations(
          ({
            [`${action.paperId}:${action.attachmentKey}`]: _dropped,
            ...rest
          }) => rest,
        );
        onNotice(
          result.indexRemoved
            ? `已取消映射，并移除通过该映射建立的 ${result.removedChunks} 个索引片段。`
            : "已取消映射。",
        );
        await scan(false);
        if (currentPaper.current) await loadDetail(currentPaper.current);
      }
    } catch (e) {
      onError(
        (action.kind === "map" ? "手动映射 · " : "取消映射 · ") + errorText(e),
      );
    } finally {
      setWorking("");
    }
  }

  return (
    <div className="mineru-panel">
      <h3>MinerU 缓存根目录</h3>
      <p>
        工作站只读取 Zotero 插件已经生成的 MinerU 解析缓存，不修改缓存，也不上传
        PDF。目录存在不等于缓存可用：以“验证实际读取”的结果为准。
      </p>
      <p role="status">
        <StatusBadge tone={roots.tone} label={roots.mode} /> {roots.headline}
      </p>
      {roots.problem && (
        <p className="settings-alert" role="alert">
          {roots.problem}
        </p>
      )}
      {inspectError && (
        <p className="settings-alert" role="alert">
          无法扫描缓存目录：{inspectError}
        </p>
      )}
      <h4>实际生效的目录</h4>
      {roots.effective.length ? (
        <ul className="settings-paths">
          {roots.effective.map((root) => (
            <li key={root}>{root}</li>
          ))}
        </ul>
      ) : (
        <p className="muted">当前没有生效的缓存目录。</p>
      )}
      <h4>候选目录</h4>
      {roots.candidates.length ? (
        <div className="table-scroll">
          <table>
            <thead>
              <tr>
                <th scope="col">目录</th>
                <th scope="col">来源</th>
                <th scope="col">存在</th>
                <th scope="col">可读取</th>
                <th scope="col">是否采用</th>
                <th scope="col">原因</th>
              </tr>
            </thead>
            <tbody>
              {roots.candidates.map((candidate, index) => (
                <tr key={`${candidate.path}:${index}`}>
                  <td>{candidate.path}</td>
                  <td>{candidate.origin}</td>
                  <td>{candidate.exists ? "是" : "否"}</td>
                  <td>{candidate.readable ? "是" : "否"}</td>
                  <td>{candidate.used ? "采用" : "未采用"}</td>
                  <td>{candidate.reason}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <p className="muted">
          {inspect ? "没有候选目录。" : "正在读取候选目录…"}
        </p>
      )}
      <PathField
        label="手动指定缓存根目录（可选；填写后只使用这个目录）"
        value={rootKnown ? rootValue : ""}
        optional
        placeholder={
          rootKnown ? "留空则使用自动发现的目录" : "正在读取已保存的目录…"
        }
        disabled={rootBusy || !rootKnown}
        onChange={(value) => {
          setRootDraft(value);
        }}
      />
      {checked && checked.message && (
        <p
          className={checked.usable ? "settings-note" : "settings-alert"}
          role={checked.usable ? "status" : "alert"}
        >
          {!checked.usable && rootChanged ? "未保存。" : ""}
          {checked.message}
        </p>
      )}
      <div className="toolbar">
        <Button
          disabled={rootBusy || !rootKnown || !rootValue.trim()}
          onClick={() => void checkRoot()}
        >
          检查目录
        </Button>
        <Button
          variant="primary"
          disabled={rootBusy || !rootKnown || !rootChanged || !rootValue.trim()}
          onClick={() => void saveRoot(rootValue.trim())}
        >
          {rootBusy ? "正在处理…" : "保存并重新扫描"}
        </Button>
        <Button
          disabled={rootBusy || !rootKnown || !savedRoot}
          onClick={() => void saveRoot("")}
        >
          清除手动设置
        </Button>
        <Button
          icon="refresh"
          disabled={scanning || rootBusy}
          onClick={() => void scan(true)}
        >
          {scanning ? "正在扫描…" : "重新扫描"}
        </Button>
        <Button onClick={() => onHelp("evidence")}>原文索引与证据帮助</Button>
      </div>

      <h3>扫描统计</h3>
      {inspect ? (
        <FactList rows={inspectStats(inspect)} />
      ) : (
        <p className="muted">{inspectError ? "没有扫描结果。" : "正在扫描…"}</p>
      )}
      {failures.length > 0 && (
        <>
          <h4>失败原因</h4>
          <ul className="settings-issues">
            {failures.map((failure, index) => (
              <li key={index}>{failure}</li>
            ))}
          </ul>
        </>
      )}

      <h3>验证实际读取</h3>
      <p>
        选择一篇文献，对它的 PDF
        附件逐个验证：实际读取缓存并解析出正文片段，才算这份缓存可用。
      </p>
      <Field
        label="查找文献"
        hint="只列出工作站已读取过的文献，最多 20 篇；输入标题、摘要或 DOI 中的词缩小范围。"
      >
        <input
          type="search"
          value={query}
          placeholder="输入标题、摘要或 DOI 中的词"
          onChange={(e) => setQuery(e.target.value)}
        />
      </Field>
      {papersError && (
        <p className="settings-alert" role="alert">
          无法读取文献列表：{papersError}
        </p>
      )}
      <Field label="文献">
        <select value={paperId} onChange={(e) => choosePaper(e.target.value)}>
          <option value="">选择文献…</option>
          {papers.map((paper) => (
            <option key={paper.id} value={paper.id}>
              {String(paper.title || paper.id).slice(0, 110)}
            </option>
          ))}
          {paperId && !papers.some((paper) => paper.id === paperId) && (
            <option value={paperId}>{paperTitle || paperId}</option>
          )}
        </select>
      </Field>
      {!papers.length && !papersError && (
        <p className="muted">
          没有找到文献。先在文献库中打开文献，工作站才知道它有哪些附件。
        </p>
      )}
      {detailError && (
        <p className="settings-alert" role="alert">
          无法读取该文献的附件：{detailError}
        </p>
      )}
      {detailLoading && !detail && (
        <p className="muted" role="status">
          正在读取这篇文献的附件…（Zotero
          未运行时需要等几秒，之后使用工作站缓存的附件列表）
        </p>
      )}
      {detail?.warning && (
        <p className="settings-note" role="status">
          附件列表来自工作站缓存（{String(detail.warning)}）。
        </p>
      )}
      {detail && !pdfs.length && (
        <p className="muted">这篇文献没有 PDF 附件。</p>
      )}
      {pdfs.map((attachment) => {
        const key = String(attachment.key);
        const cache = attachmentCacheView(attachment);
        const raw = validations[`${paperId}:${key}`];
        const view = raw ? validationView(raw) : undefined;
        const declared: Row[] =
          raw?.stage === "parent-mismatch" &&
          Array.isArray(raw.resolution?.declared)
            ? raw.resolution.declared
            : [];
        return (
          <article className="mineru-attachment" key={key}>
            <header>
              <strong title={key}>{attachmentName(attachment)}</strong>
              <StatusBadge tone={cache.tone} label={cache.label} />
              <span className="muted">{cache.indexed}</span>
            </header>
            <div className="toolbar">
              <Button
                icon="play"
                disabled={Boolean(working)}
                onClick={() => void validate(key)}
              >
                {working === `validate:${key}` ? "正在读取…" : "验证实际读取"}
              </Button>
              {view?.needsIndex && (
                <Button
                  disabled={Boolean(working)}
                  onClick={() => void buildIndex(key)}
                >
                  {working === `index:${key}` ? "正在建立索引…" : "建立索引"}
                </Button>
              )}
              {cache.mapped && (
                <Button
                  variant="danger"
                  disabled={Boolean(working)}
                  onClick={() =>
                    setPending({
                      kind: "unmap",
                      paperId,
                      attachmentKey: key,
                      title: paperTitle,
                      file: attachmentName(attachment),
                    })
                  }
                >
                  取消手动映射
                </Button>
              )}
            </div>
            {view && (
              <div className="mineru-validation" role="status">
                <p>
                  <StatusBadge tone={view.tone} label={view.headline} />{" "}
                  {view.message}
                </p>
                <ul className="settings-checks">
                  {view.checks.map((check) => (
                    <li key={check.name} data-ok={check.ok}>
                      <span className="check-state">
                        {check.ok ? "通过" : "未通过"}
                      </span>
                      <strong>{check.name}</strong>
                      <span className="check-detail">{check.detail}</span>
                    </li>
                  ))}
                </ul>
                {view.warnings.map((warning, index) => (
                  <p className="settings-note" key={index}>
                    {warning}
                  </p>
                ))}
                {view.samples.map((sample, index) => (
                  <blockquote key={index}>
                    {sample.excerpt}
                    <small>{sample.where}</small>
                  </blockquote>
                ))}
                {declared.map((entry) => (
                  <p key={String(entry.cacheDir)}>
                    缓存 {String(entry.cacheDir)}{" "}
                    记录的是这个附件，但记录的文献与当前文献不一致。
                    <Button
                      small
                      disabled={Boolean(working)}
                      onClick={() =>
                        setPending({
                          kind: "map",
                          paperId,
                          title: paperTitle,
                          cache: {
                            ...entry,
                            name: String(entry.cacheDir),
                          },
                          attachment,
                          declared: true,
                        })
                      }
                    >
                      仍然使用这份缓存…
                    </Button>
                  </p>
                ))}
              </div>
            )}
          </article>
        );
      })}

      <h3>没有来源记录的缓存</h3>
      <p>
        旧版插件或其他工具生成的缓存没有记录它属于哪个附件。工作站不会根据目录编号、文件名或“同一篇文献”来猜测归属；确认某份缓存属于某个附件时，可以手动映射。
      </p>
      {unmapped.length > 0 && (
        <Field
          label="映射目标"
          hint={
            targetAttachment
              ? "下面每份缓存的“映射到所选附件…”都指向这个附件；映射前会再请你确认。"
              : "先在上方“验证实际读取”中选择文献，再在这里选择要映射到的 PDF 附件。"
          }
        >
          <select
            value={target}
            disabled={!pdfs.length}
            onChange={(e) => setTarget(e.target.value)}
          >
            <option value="">
              {pdfs.length
                ? `选择《${paperTitle.slice(0, 60)}》的附件…`
                : "尚未选择文献"}
            </option>
            {pdfs.map((attachment) => (
              <option key={attachment.key} value={attachment.key}>
                {attachmentName(attachment)}
              </option>
            ))}
          </select>
        </Field>
      )}
      {unmapped.map((item) => {
        const label = unmappedLabel(item);
        const obstacle = mappingObstacle(item, targetAttachment);
        const assigned = Array.isArray(item.mappedTo)
          ? item.mappedTo.length
          : 0;
        return (
          <div className="mineru-cache" key={String(item.cacheDir)}>
            <div>
              <strong title={String(item.cacheDir)}>{label.title}</strong>
              <span className="muted">{label.detail}</span>
              {assigned > 0 && (
                <span className="muted">已手动映射给 {assigned} 个附件</span>
              )}
            </div>
            <Button
              disabled={Boolean(working) || Boolean(obstacle)}
              title={obstacle || undefined}
              onClick={() =>
                targetAttachment &&
                setPending({
                  kind: "map",
                  paperId,
                  title: paperTitle,
                  cache: item,
                  attachment: targetAttachment,
                  declared: false,
                })
              }
            >
              映射到所选附件…
            </Button>
          </div>
        );
      })}
      {inspect && !unmapped.length && (
        <p className="muted">没有发现缺少来源记录的缓存。</p>
      )}
      {inspect?.unmappedItemsTruncated === true && (
        <p className="muted">数量较多，只列出了前 200 份。</p>
      )}

      <h3>手动映射</h3>
      {mappings.length ? (
        mappings.map((mapping) => (
          <div
            className="mineru-cache"
            key={`${mapping.paperId}:${mapping.attachmentKey}`}
          >
            <div>
              <strong title={String(mapping.paperId)}>
                {String(mapping.paperTitle || mapping.paperId)}
              </strong>
              <span className="muted">
                附件{" "}
                {String(
                  mapping.attachmentFilename ||
                    mapping.attachmentTitle ||
                    mapping.attachmentKey,
                )}{" "}
                ← {String(mapping.cacheDir)}
              </span>
              <span className="muted">
                {formatTime(mapping.mappedAt)} 由你确认
                {mapping.cacheFound === true
                  ? ""
                  : "；这份缓存已不在当前生效的目录中"}
              </span>
            </div>
            <Button
              variant="danger"
              disabled={Boolean(working)}
              onClick={() =>
                setPending({
                  kind: "unmap",
                  paperId: String(mapping.paperId),
                  attachmentKey: String(mapping.attachmentKey),
                  title: String(mapping.paperTitle || mapping.paperId),
                  file: String(
                    mapping.attachmentFilename || mapping.attachmentKey,
                  ),
                })
              }
            >
              取消映射
            </Button>
          </div>
        ))
      ) : (
        <p className="muted">{inspect ? "没有手动映射。" : "正在读取…"}</p>
      )}

      {pending?.kind === "map" && (
        <ConfirmDialog
          title="确认手动映射"
          confirmLabel="确认映射"
          onCancel={() => setPending(undefined)}
          onConfirm={() => void confirmed(pending)}
        >
          <p>
            {mappingConfirmation(
              pending.cache,
              pending.title,
              pending.attachment,
              pending.declared,
            )}
          </p>
        </ConfirmDialog>
      )}
      {pending?.kind === "unmap" && (
        <ConfirmDialog
          title="取消手动映射？"
          confirmLabel="取消映射"
          danger
          onCancel={() => setPending(undefined)}
          onConfirm={() => void confirmed(pending)}
        >
          <p>
            文献《{pending.title}》的附件“{pending.file}
            ”将不再使用手动指定的缓存。通过这份映射建立的索引片段会一并移除，缓存文件本身不受影响。
          </p>
        </ConfirmDialog>
      )}
    </div>
  );
}
