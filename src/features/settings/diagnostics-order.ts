import { diagnosticCheckIds } from "./diagnostics-model.ts";

export const diagnosticsOrderKey = "diagnosticsModuleOrder";
export const diagnosticModuleIds = ["agent-connection", ...diagnosticCheckIds] as const;
export type DiagnosticModuleId = typeof diagnosticModuleIds[number];

export function diagnosticsOrder(value: unknown): DiagnosticModuleId[] {
  const saved = Array.isArray(value) ? value : [];
  return [...new Set([...saved, ...diagnosticModuleIds])]
    .filter((id): id is DiagnosticModuleId => diagnosticModuleIds.includes(id as DiagnosticModuleId));
}

export function moveDiagnosticModule(value: unknown, id: DiagnosticModuleId, direction: -1 | 1): DiagnosticModuleId[] {
  const order = diagnosticsOrder(value);
  const from = order.indexOf(id), to = from + direction;
  if (from >= 0 && to >= 0 && to < order.length) [order[from], order[to]] = [order[to], order[from]];
  return order;
}
