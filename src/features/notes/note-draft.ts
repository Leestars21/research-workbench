export type NoteDraft = {
  content: string;
  baseContent: string;
  savedAt: string;
};

export function parseDraft(value: string | null): NoteDraft | undefined {
  if (!value) return;
  try {
    const parsed = JSON.parse(value);
    if (
      typeof parsed.content === "string" &&
      typeof parsed.baseContent === "string" &&
      typeof parsed.savedAt === "string"
    )
      return parsed;
  } catch {
    /* A damaged draft must not replace a saved note. */
  }
}

export function recoverDraft(
  draft: NoteDraft | undefined,
  savedContent: string,
) {
  if (!draft || draft.content === savedContent)
    return { state: "none" as const, content: savedContent };
  return {
    state:
      draft.baseContent === savedContent
        ? ("restore" as const)
        : ("conflict" as const),
    content: draft.content,
  };
}

export function draftStorageKey(id: string) {
  return "rwb.note.draft.v1:" + id;
}

export function loadDraft(
  read: (key: string) => string | null,
  write: (key: string, value: string) => void,
  id: string,
  legacyId?: string,
) {
  const key = draftStorageKey(id),
    current = read(key);
  if (current !== null) return { draft: parseDraft(current), migrated: false };
  const marker = key + ":legacy-copied";
  if (!legacyId || legacyId === id || read(marker) === "true")
    return { draft: undefined, migrated: false };
  const previous = read(draftStorageKey(legacyId)),
    draft = parseDraft(previous);
  if (!draft) return { draft: undefined, migrated: false };
  write(key, previous!);
  write(marker, "true");
  return { draft, migrated: true };
}
