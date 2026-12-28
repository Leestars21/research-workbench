export type AnswerReturnView = { owner: string; messageId?: string; attemptId?: string; runId?: string; scrollTop: number; range?: Range; textRange?: { start: number; end: number; text: string }; focus?: HTMLElement; focusLink?: string; selection?: { start: number; end: number } };

export function captureAnswerReturn(viewport: HTMLElement, owner: string, messageId?: string): AnswerReturnView {
  const selection = window.getSelection();
  const range = selection?.rangeCount && viewport.contains(selection.getRangeAt(0).commonAncestorContainer) ? selection.getRangeAt(0).cloneRange() : undefined;
  const focus = document.activeElement instanceof HTMLElement ? document.activeElement : undefined;
  const input = focus instanceof HTMLTextAreaElement || focus instanceof HTMLInputElement ? focus : undefined;
  const message = Array.from(viewport.querySelectorAll<HTMLElement>("[data-message-id]")).find(node => node.dataset.messageId === messageId);
  let textRange: AnswerReturnView["textRange"];
  if (range && message?.contains(range.commonAncestorContainer)) {
    const prefix = range.cloneRange(); prefix.selectNodeContents(message); prefix.setEnd(range.startContainer, range.startOffset);
    const start = prefix.toString().length, text = range.toString(); textRange = { start, end: start + text.length, text };
  }
  return { owner, messageId, attemptId: message?.dataset.attemptId, runId: message?.dataset.modelRunId, scrollTop: viewport.scrollTop, range, textRange, focus, focusLink: focus instanceof HTMLAnchorElement && message?.contains(focus) ? focus.getAttribute("href") || undefined : undefined, selection: input ? { start: input.selectionStart || 0, end: input.selectionEnd || 0 } : undefined };
}

export function restoreAnswerReturn(viewport: HTMLElement, snapshot: AnswerReturnView, owner: string): boolean {
  const message = Array.from(viewport.querySelectorAll<HTMLElement>("[data-message-id]")).find(node => node.dataset.messageId === snapshot.messageId);
  if (snapshot.owner !== owner || snapshot.messageId && (!message || message.dataset.attemptId !== snapshot.attemptId || message.dataset.modelRunId !== snapshot.runId)) return false;
  const focus = snapshot.focus?.isConnected ? snapshot.focus : snapshot.focusLink && Array.from(message?.querySelectorAll<HTMLAnchorElement>("a[href]") || []).find(node => node.getAttribute("href") === snapshot.focusLink);
  focus && focus.focus({ preventScroll: true });
  const saved = snapshot.textRange;
  let range = snapshot.range?.commonAncestorContainer.isConnected && (!saved || snapshot.range.toString() === saved.text) ? snapshot.range : undefined;
  if (!range && message && saved && message.textContent?.slice(saved.start, saved.end) === saved.text) {
    const walker = document.createTreeWalker(message, NodeFilter.SHOW_TEXT); let offset = 0, node: Node | null;
    const rebuilt = document.createRange(); let started = false;
    while ((node = walker.nextNode())) {
      const length = node.textContent?.length || 0;
      if (!started && saved.start <= offset + length) { rebuilt.setStart(node, saved.start - offset); started = true; }
      if (started && saved.end <= offset + length) { rebuilt.setEnd(node, saved.end - offset); range = rebuilt; break; }
      offset += length;
    }
  }
  if (range) { const selection = window.getSelection(); selection?.removeAllRanges(); selection?.addRange(range); }
  if (!range && snapshot.selection && (snapshot.focus instanceof HTMLInputElement || snapshot.focus instanceof HTMLTextAreaElement)) snapshot.focus.setSelectionRange(snapshot.selection.start, snapshot.selection.end);
  viewport.scrollTop = snapshot.scrollTop;
  return true;
}
