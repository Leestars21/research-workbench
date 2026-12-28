import type { ModelRequest, ModelResult } from "../shared/contracts.ts";
import { ModelError } from "../shared/contracts.ts";
import { measureContextInput, serializedMaterialText, serializedRulesText, type ContextInputMeasure } from "../shared/context-meter.ts";
import { assertContextBudgetReady, commitContextBudgetTurn, completedContextBudgetReceipt, prepareContextBudgetTurn,
  type ContextBudgetLedger, type ContextBudgetReceipt } from "../shared/context-budget.ts";

/** Called at the existing serializer/send boundary, including locally appended history. */
export type ModelInputObserver = {
  prepare(text: string, parts?: Parameters<typeof measureContextInput>[0], turnId?: string): ContextInputMeasure;
  submitted(): void;
  complete(result: ModelResult): void;
  close(): void;
};

function suppliedToolText(prompt: string): string | null {
  const opening = "\n<workbench_tool_receipt>\n", closing = "\n</workbench_tool_receipt>";
  const start = prompt.lastIndexOf(opening);
  if (start < 0) return "";
  const end = prompt.indexOf(closing, start + opening.length);
  return end < 0 ? null : prompt.slice(start + opening.length, end);
}

export function modelInputBudget(input: {
  ledger: ContextBudgetLedger; request: ModelRequest; turnId: string; cancelled(): boolean;
  publish(meter: ContextInputMeasure): void;
}): ModelInputObserver {
  let receipt: ContextBudgetReceipt | undefined, meter: ContextInputMeasure | undefined, submitted = false;
  const record = input.request.contextRecord || {};
  const readReceipts = record.paperReadTrace || record.projectReadTrace;
  const identity = { workspaceId: input.ledger.identity.workspaceId, runId: input.ledger.identity.taskId,
    ...(record.projectId ? { projectId: record.projectId } : {}),
    ...(Array.isArray(input.request.businessTools?.paperIds) ? { paperIds: input.request.businessTools.paperIds } : {}) };
  const publish = (budget: ContextBudgetReceipt) => {
    if (!meter) return;
    meter = { ...meter, budget, cumulativeInput: budget.cumulativeInput, cumulativeOutput: budget.cumulativeOutput };
    input.publish(meter);
  };
  return {
    prepare(text, parts, turnId) {
      meter = measureContextInput({
        initialText: typeof record.initialMaterialText === "string" ? record.initialMaterialText
          : parts?.initialText !== undefined ? parts.initialText : serializedMaterialText(text, input.request.context),
        historyText: typeof record.continuityText === "string" ? record.continuityText : parts?.historyText,
        rulesText: (() => { const header = serializedRulesText(text);
          return typeof record.mandatoryRulesText === "string" ? (header || "") + record.mandatoryRulesText : header; })(),
        toolOutputText: suppliedToolText(input.request.prompt),
        currentInputText: text, readReceipts: Array.isArray(readReceipts) ? readReceipts : parts?.readReceipts,
        identity,
      });
      receipt = prepareContextBudgetTurn(input.ledger, { turnId: turnId || input.turnId,
        currentInputText: text, readCharacters: meter.reads?.unicodeCharacters ?? null, cancelled: input.cancelled() });
      publish(receipt);
      try { assertContextBudgetReady(receipt); }
      catch (problem) { throw new ModelError(receipt.status === "cancelled" ? "cancelled" : "config",
        problem instanceof Error ? problem.message : String(problem)); }
      return meter;
    },
    submitted() {
      if (!receipt || submitted) return;
      commitContextBudgetTurn(input.ledger, receipt, { sent: true }); submitted = true;
      publish(completedContextBudgetReceipt(input.ledger, receipt));
    },
    complete(result) {
      if (!receipt || !meter || !submitted) return;
      commitContextBudgetTurn(input.ledger, receipt, { sent: true, modelOutputText: result.text });
      const output = measureContextInput({ modelOutputText: result.text, usage: result.usage });
      meter = { ...meter, modelOutput: output.modelOutput, actualTokens: output.actualTokens };
      publish(completedContextBudgetReceipt(input.ledger, receipt));
    },
    close() {
      if (receipt?.status === "ready") publish(completedContextBudgetReceipt(input.ledger, receipt));
    },
  };
}
