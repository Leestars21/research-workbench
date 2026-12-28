import { useCallback, useRef, useState, type SetStateAction } from "react";
import { captureFeedbackOrigin, type FeedbackOrigin } from "./feedback-origin";

export type SetFeedback = (value: SetStateAction<string>, origin?: FeedbackOrigin | null) => void;

/** Freeze the originating action when feedback is set, including repeated equal messages. */
export function useFeedbackState(): [string, SetFeedback, FeedbackOrigin | null] {
  const [state, setState] = useState<{ message: string; origin: FeedbackOrigin | null }>({ message: "", origin: null });
  const pending = useRef<FeedbackOrigin | null>(null);
  const update = useCallback((value: SetStateAction<string>, explicit?: FeedbackOrigin | null) => {
    const captured = captureFeedbackOrigin() || null;
    if (value === "") pending.current = explicit === undefined ? captured : explicit;
    const origin = explicit === undefined ? pending.current || captured : explicit;
    if (value !== "") pending.current = null;
    // A fresh receipt also restarts equal-message feedback after a second save.
    const receipt = origin ? { ...origin } : null;
    setState(current => ({ message: typeof value === "function" ? value(current.message) : value, origin: receipt }));
  }, []);
  return [state.message, update, state.origin];
}
