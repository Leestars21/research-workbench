import { useId, useState } from "react";
import { call as coreCall } from "../../shared/api";
import { Button, Dialog, Icon } from "../../shared/ui";
import {
  confirmChoice,
  type CoreCall,
  type PickerCandidate,
  type PickerRequest,
} from "./attachment-picker";
import "./library.css";

/** The candidates as a radio group. A PDF without a local file is listed but cannot be picked. */
export function AttachmentChoiceList({
  candidates,
  selected,
  onSelect,
  onConfirm,
  name,
}: {
  candidates: PickerCandidate[];
  selected: string;
  onSelect(key: string): void;
  /** Double-click on a row. */
  onConfirm?(key: string): void;
  name: string;
}) {
  return (
    <div
      className="lit-choice-list"
      role="radiogroup"
      aria-label="可选的 PDF 附件"
    >
      {candidates.map((item) => (
        <label
          key={item.key}
          className={
            "lit-choice" +
            (selected === item.key ? " selected" : "") +
            (item.available ? "" : " unavailable")
          }
          onDoubleClick={() => item.available && onConfirm?.(item.key)}
        >
          <input
            type="radio"
            name={name}
            value={item.key}
            checked={selected === item.key}
            disabled={!item.available}
            onChange={() => onSelect(item.key)}
          />
          <span className="lit-choice-main">
            <span className="lit-choice-title">
              <span
                className="lit-badge"
                data-tone={item.role ? "accent" : "muted"}
              >
                {item.roleLabel}
              </span>
              <strong title={item.filename || item.name}>{item.name}</strong>
              {item.preferred && (
                <span className="lit-badge" data-tone="accent">
                  当前首选
                </span>
              )}
            </span>
            <span className="lit-choice-facts">
              {item.filename && item.filename !== item.name && (
                <span title={item.filename}>{item.filename}</span>
              )}
              <span>{item.sizeLabel}</span>
              <span data-tone={item.available ? "ok" : "warn"}>
                {item.available ? "可打开" : "本机没有文件，无法打开"}
              </span>
              <span data-tone={item.mineru.tone}>
                MinerU：{item.mineru.label}
              </span>
              <span>Key {item.key}</span>
            </span>
          </span>
        </label>
      ))}
    </div>
  );
}

function PickerBody({
  request,
  call,
  paperTitle,
}: {
  request: PickerRequest;
  call: CoreCall;
  paperTitle?: string;
}) {
  const name = useId();
  const usable = request.candidates.filter((item) => item.available);
  // Preselect only what is beyond doubt; with several PDFs the user picks explicitly.
  const [selected, setSelected] = useState(
    usable.length === 1 ? usable[0].key : "",
  );
  const [makePreferred, setMakePreferred] = useState(
    request.reason === "preferred-unavailable",
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function confirm(key = selected) {
    if (!key || busy) return;
    setBusy(true);
    setError("");
    const outcome = await confirmChoice(
      call,
      request.paperId,
      key,
      makePreferred,
    );
    if (outcome.ok) request.finish(outcome.ref);
    else {
      setError(outcome.message);
      setBusy(false);
    }
  }
  return (
    <Dialog
      title={`选择附件${request.purpose ? " · " + request.purpose : ""}`}
      onClose={() => request.finish(null)}
    >
      <div className="lit-picker">
        {paperTitle && (
          <p className="lit-picker-paper" title={paperTitle}>
            {paperTitle}
          </p>
        )}
        <p className="lit-banner" data-tone="warn" role="note">
          <Icon name="info" size={15} />
          <span>{request.message}</span>
        </p>
        <AttachmentChoiceList
          candidates={request.candidates}
          selected={selected}
          onSelect={setSelected}
          onConfirm={(key) => {
            setSelected(key);
            void confirm(key);
          }}
          name={name}
        />
        <label className="lit-check">
          <input
            type="checkbox"
            checked={makePreferred}
            onChange={(event) => setMakePreferred(event.target.checked)}
          />
          <span>
            设为此文献的首选附件
            <small>
              以后阅读和询问 Agent 时直接使用它，不再询问；可在文献详情页更改。
            </small>
          </span>
        </label>
        {error && (
          <p className="lit-banner" data-tone="danger" role="alert">
            <Icon name="warning" size={15} />
            <span>{error}</span>
          </p>
        )}
        <div className="lit-picker-actions">
          <Button onClick={() => request.finish(null)}>取消</Button>
          <Button
            variant="primary"
            disabled={!selected || busy}
            onClick={() => void confirm()}
          >
            {busy ? "正在保存…" : "使用此附件"}
          </Button>
        </div>
      </div>
    </Dialog>
  );
}

/**
 * The chooser for one `PickerRequest` (see `createAttachmentPicker`). The dialog answers the
 * request itself: with the chosen attachment, or with `null` when it is closed.
 */
export default function AttachmentPicker({
  request,
  call = coreCall,
  paperTitle,
}: {
  request: PickerRequest;
  /** Core access; the shared `call` unless a test injects another. */
  call?: CoreCall;
  /** Shown above the candidates so the user sees which paper is meant. */
  paperTitle?: string;
}) {
  // Keyed by request: the next chooser in the queue starts with a clean selection.
  return (
    <PickerBody
      key={request.id}
      request={request}
      call={call}
      paperTitle={paperTitle}
    />
  );
}
