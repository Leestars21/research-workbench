import { useState } from "react";
import { Row } from "../../shared/api";
export default function ApprovalCard({
  request,
  onRespond,
}: {
  request: Row;
  onRespond: (args: Row) => void;
}) {
  const [answers, setAnswers] = useState<Record<string, string>>({});
  const params = request.params || request.request || {};
  const questions = params.questions || [],
    isInput = request.method?.includes("requestUserInput"),
    isPermissions = request.method === "item/permissions/requestApproval";
  const id = request.requestId || request.id;
  return (
    <div className="approval">
      <strong>{isInput ? "Agent 需要你的回答" : "需要你的审批"}</strong>
      {isInput ? (
        questions.map((q: Row) => (
          <label key={q.id}>
            <p>{q.question || q.header}</p>
            {q.options?.length && (
              <select
                aria-label={q.header || q.id}
                value={answers[q.id] || ""}
                onChange={(e) =>
                  setAnswers((prev) => ({ ...prev, [q.id]: e.target.value }))
                }
              >
                <option value="">请选择或直接填写</option>
                {q.options.map((o: Row) => (
                  <option key={o.label} value={o.label}>
                    {o.label} · {o.description}
                  </option>
                ))}
              </select>
            )}
            <textarea
              placeholder="你的回答"
              value={answers[q.id] || ""}
              onChange={(e) =>
                setAnswers((prev) => ({ ...prev, [q.id]: e.target.value }))
              }
            />
          </label>
        ))
      ) : (
        <>
          <p>
            {params.reason ||
              params.justification ||
              params.toolCall?.title ||
              "Agent 请求执行额外操作，请核对下面的说明。"}
          </p>
          {params.command && (
            <pre>
              {Array.isArray(params.command)
                ? params.command.join(" ")
                : params.command}
            </pre>
          )}
          {params.cwd && <small>工作位置：{params.cwd}</small>}
        </>
      )}
      <div className="approval-facts">
        {params.path && <p>目标文件：{params.path}</p>}
        {params.permissions?.fileSystem?.read?.length > 0 && <p>请求读取：{params.permissions.fileSystem.read.join("、")}</p>}
        {params.permissions?.fileSystem?.write?.length > 0 && <p>请求写入：{params.permissions.fileSystem.write.join("、")}</p>}
        <button onClick={() => void navigator.clipboard.writeText(JSON.stringify(params, null, 2))}>复制完整请求供排查</button>
      </div>
      {isPermissions && (
        <p>此请求扩大权限。本版可拒绝或取消，请先核对具体操作。</p>
      )}
      {isInput && (
        <button
          disabled={questions.some((q: Row) => !answers[q.id]?.trim())}
          onClick={() =>
            onRespond({
              requestId: id,
              answers: Object.fromEntries(
                questions.map((q: Row) => [q.id, { answers: [answers[q.id]] }]),
              ),
            })
          }
        >
          提交回答
        </button>
      )}
      {(isInput || isPermissions
        ? ["decline", "cancel"]
        : ["accept", "decline", "cancel"]
      ).map((decision) => (
        <button
          key={decision}
          onClick={() => onRespond({ requestId: id, decision })}
        >
          {decision === "accept"
            ? "允许此次操作"
            : decision === "decline"
              ? "拒绝"
              : "取消"}
        </button>
      ))}
    </div>
  );
}
