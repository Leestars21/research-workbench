import { useEffect, useMemo, useRef, useState } from "react";
import { errorText, type Row } from "../../shared/api";
import { latestOnly } from "../../shared/contracts";
import { Markdown } from "./Markdown";
import {
  failNoteImages,
  initialNoteImages,
  mergeLoadedImages,
  type NoteImages,
} from "./markdown-policy";
import "./notes.css";

type CoreCall = (op: string, args?: Row) => Promise<any>;

/**
 * The pictures of one Zotero note. Pictures embedded in the note text are available at
 * once; pictures stored as attachments of the note are read with `library.note.images`,
 * once per note and only when `enabled` — the caller turns it on when the note is actually
 * shown. Pictures that could not be read are tried again when the paper is read again.
 * Returns `undefined` when there is no Zotero note to read pictures for.
 */
export function useNoteImages(options: {
  call: CoreCall;
  paperId: string;
  noteKey: string;
  /** `zoteroNotes[].images` of the note. */
  images: unknown;
  /** Changes when the content of the note changes (its `contentSha256`). */
  revision?: string;
  enabled?: boolean;
}): NoteImages | undefined {
  const {
    call,
    paperId,
    noteKey,
    images,
    revision = "",
    enabled = true,
  } = options;
  const identity = [paperId, noteKey, revision].join("\n");
  // The array is a new object after every reload; the note and its revision (not the
  // array identity) say whether the note is another one.
  const initial = useMemo(() => initialNoteImages(images), [identity]);
  const guard = useRef(latestOnly()).current;
  const latestCall = useRef(call);
  latestCall.current = call;
  const wanted = enabled && !!noteKey && initial.pending.length > 0;
  const [state, setState] = useState<NoteImages>(() => ({
    ...initial.state,
    loading: wanted,
  }));
  /** The note `state` belongs to, the note a request was sent for, and how it ended. */
  const progress = useRef({ shown: identity, requested: "", failed: false });
  const lastImages = useRef(images);
  useEffect(() => {
    const current = progress.current;
    const reloaded = lastImages.current !== images;
    lastImages.current = images;
    if (current.shown !== identity) {
      // Another note, or the same note with new content: an answer still on its way
      // belongs to the old one, and so does what is on screen.
      guard.cancel();
      progress.current = { shown: identity, requested: "", failed: false };
      setState({ ...initial.state, loading: false });
    } else if (reloaded && current.failed) {
      // The paper was read again (for example after Zotero was started): try once more.
      current.requested = "";
    }
    // Read once per note; folding the note away and opening it again asks nothing.
    if (!wanted || progress.current.requested === identity) return;
    progress.current.requested = identity;
    progress.current.failed = false;
    const ticket = guard.next();
    setState((previous) => ({ ...previous, loading: true }));
    latestCall.current("library.note.images", { paperId, noteKey }).then(
      (result) => {
        if (!guard.isCurrent(ticket)) return;
        const failures = (result as Row | undefined)?.failures;
        progress.current.failed =
          Array.isArray(failures) && failures.length > 0;
        setState((previous) =>
          mergeLoadedImages(previous, initial.pending, result),
        );
      },
      (error) => {
        if (!guard.isCurrent(ticket)) return;
        progress.current.failed = true;
        setState((previous) =>
          failNoteImages(previous, initial.pending, errorText(error)),
        );
      },
    );
  }, [identity, images, initial, wanted, guard, paperId, noteKey]);
  useEffect(() => () => guard.cancel(), [guard]);
  return noteKey ? state : undefined;
}

/**
 * The text of one Zotero note, read-only. Core has already turned the note's HTML into
 * restricted Markdown; nothing of the original HTML reaches this view.
 */
export function ZoteroNoteBody({
  call,
  paperId,
  noteKey,
  markdown,
  images,
  revision,
  onLink,
}: {
  call: CoreCall;
  paperId: string;
  noteKey: string;
  markdown: string;
  images: unknown;
  revision?: string;
  onLink?: (href: string) => void;
}) {
  const loaded = useNoteImages({ call, paperId, noteKey, images, revision });
  return (
    <div className="note-markdown">
      <Markdown text={markdown} images={loaded} onLink={onLink} />
    </div>
  );
}
