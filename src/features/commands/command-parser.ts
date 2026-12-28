import type { CommandDefinition } from "./command-registry.ts";
import { normalizeCommandName } from "./command-settings.ts";

export type SlashToken = { start: number; end: number; query: string; name: string };
export type CommandInput = { command: CommandDefinition; token: SlashToken; arguments: string; remainingText: string };
export type ComposerCommandKey = { key: string; isComposing?: boolean; keyCode?: number; shiftKey?: boolean; altKey?: boolean; metaKey?: boolean };
const tokenPattern = /^\s*\/([\p{L}\p{N}_-]*)/u;
function firstToken(text: string): SlashToken | undefined {
  const match = tokenPattern.exec(text);
  if (!match || match[0].length < text.length && !/\s/.test(text[match[0].length])) return;
  const start = match[0].length - match[1].length - 1;
  return { start, end: match[0].length, query: normalizeCommandName(match[1]), name: match[1] };
}
export function parseSlashToken(text: string, selectionStart: number, selectionEnd = selectionStart, composing = false): SlashToken | undefined {
  if (composing || selectionStart !== selectionEnd) return;
  const token = firstToken(text);
  if (!token || selectionStart <= token.start || selectionStart > token.end) return;
  return { ...token, query: normalizeCommandName(text.slice(token.start + 1, selectionStart)) };
}
export function parseCommandInput(text: string, commands: CommandDefinition[]): CommandInput | undefined {
  const token = firstToken(text);
  if (!token?.query) return;
  const command = commands.find(item => [item.name, ...item.aliases].some(name => normalizeCommandName(name) === token.query));
  if (!command) return;
  const remainingText = text.slice(0, token.start) + text.slice(token.end).replace(/^[\t ]+/, "");
  return { command, token, arguments: text.slice(token.end).replace(/^\s+/, ""), remainingText };
}
export function replaceSlashToken(text: string, token: SlashToken, replacement = ""): { text: string; caret: number } {
  return { text: text.slice(0, token.start) + replacement + text.slice(token.end), caret: token.start + replacement.length };
}
export function commandKeyIntent(event: ComposerCommandKey, menuOpen: boolean): "previous" | "next" | "confirm" | "close" | "none" {
  if (!menuOpen || event.isComposing || event.keyCode === 229 || event.shiftKey || event.altKey || event.metaKey) return "none";
  return ({ ArrowUp: "previous", ArrowDown: "next", Enter: "confirm", Escape: "close" } as const)[event.key as "ArrowUp"] || "none";
}
export type CompositionState = { active: boolean; endedAt: number };
export function composerCompositionActive(event: ComposerCommandKey, state: CompositionState, now: number, guardMs = 80): boolean {
  return Boolean(state.active || event.isComposing || event.keyCode === 229 ||
    ["Enter", "Escape", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(event.key) && now >= state.endedAt && now - state.endedAt <= guardMs);
}
