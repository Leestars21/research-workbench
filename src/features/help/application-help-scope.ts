import type { ModelRunOrigin } from "../../shared/contracts.ts";
import type { BusinessToolScope } from "../../shared/business-contracts.ts";

/** Add only packaged, read-only application help to the visible frozen tool scope. */
export function applicationHelpScope(
  workspaceId: string,
  origin: ModelRunOrigin,
  scope?: BusinessToolScope,
): BusinessToolScope {
  if (scope) {
    if (
      scope.toolIds.includes("business.help.read") ||
      scope.toolIds.length >= 24
    )
      return scope;
    return { ...scope, toolIds: [...scope.toolIds, "business.help.read"] };
  }
  return {
    formatVersion: 1,
    workspaceId,
    origin,
    toolIds: ["business.help.read"],
    allowNetwork: false,
    maxCalls: 6,
  };
}

/** Upgrade the known 0.4.7 role-preview binding, without changing any grant or budget. */
export function bindResearchHelpScope(scope: BusinessToolScope | undefined, runId: string): BusinessToolScope | undefined {
  if (!scope || scope.formatVersion !== 1 || !scope.workspaceId ||
      scope.origin?.module !== "research" || scope.origin.objectId || scope.origin.projectId ||
      Object.keys(scope.origin).some(key => key !== "module") ||
      !Array.isArray(scope.toolIds) || scope.toolIds.length !== 1 || scope.toolIds[0] !== "business.help.read" ||
      scope.allowNetwork !== false || scope.maxCalls !== 6) return scope;
  return { ...scope, origin: { module: "research", objectId: runId } };
}

function sameJsonValue(first: unknown, second: unknown): boolean {
  if (first === second) return true;
  if (Array.isArray(first))
    return Array.isArray(second) && first.length === second.length &&
      first.every((value, index) => sameJsonValue(value, second[index]));
  if (!first || !second || typeof first !== "object" || typeof second !== "object" || Array.isArray(second)) return false;
  const left = first as Record<string, unknown>, right = second as Record<string, unknown>;
  const keys = Object.keys(left);
  return keys.length === Object.keys(right).length && keys.every(key =>
    Object.hasOwn(right, key) && sameJsonValue(left[key], right[key]));
}

/** Restore only the help extension already frozen by this run; changed sources stay changed. */
export function restoreApplicationHelpScope(
  workspaceId: string,
  origin: ModelRunOrigin,
  scope: BusinessToolScope | undefined,
  savedScope: BusinessToolScope | undefined,
): BusinessToolScope | undefined {
  if (!savedScope?.toolIds?.includes("business.help.read")) return scope;
  const extended = applicationHelpScope(workspaceId, origin, scope);
  return sameJsonValue(JSON.parse(JSON.stringify(extended)), savedScope) ? extended : scope;
}
