export type ComposerKey = {
  key: string;
  shiftKey?: boolean;
  altKey?: boolean;
  metaKey?: boolean;
  isComposing?: boolean;
  keyCode?: number;
};

/** Enter used to confirm an IME candidate must never submit a question. */
export function shouldSendQuestion(event: ComposerKey, canSend: boolean): boolean {
  return canSend && event.key === "Enter" && !event.shiftKey && !event.altKey &&
    !event.metaKey && !event.isComposing && event.keyCode !== 229;
}
