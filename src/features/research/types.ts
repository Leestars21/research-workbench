/**
 * Types shared by the research modules. Type-only: nothing here exists at run time.
 */
import type { Row } from "../../shared/api.ts";

/** `call(op, args)` of `shared/api`, injected so that logic can be tested without Tauri. */
export type CoreCall = (op: string, args?: Row) => Promise<any>;

/** A paper as the shell lists it: at least an id, usually a title and year. */
export type PaperBrief = Row & { id: string; title?: string };
