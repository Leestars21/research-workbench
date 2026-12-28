// The translation store bound to the desktop Core, and its React hook.
import { useSyncExternalStore } from "react";
import { call } from "../../shared/api";
import { createTranslateStore } from "./translate-store";

/**
 * Sent on `window` after a translation setting was stored (`detail: {key, value, source}`).
 * Any part of the application may send the same event after it stored a setting itself;
 * the translation settings are then read again.
 */
export const SETTINGS_CHANGED_EVENT = "workbench-settings-changed";
const OWN_SOURCE = "translate";

export const translateStore = createTranslateStore(call, {
  onSaved: (key, value) =>
    window.dispatchEvent(
      new CustomEvent(SETTINGS_CHANGED_EVENT, {
        detail: { key, value, source: OWN_SOURCE },
      }),
    ),
});
window.addEventListener(SETTINGS_CHANGED_EVENT, (event) => {
  if ((event as CustomEvent).detail?.source !== OWN_SOURCE)
    void translateStore.loadSettings();
});

export function useTranslate() {
  return useSyncExternalStore(
    translateStore.subscribe,
    translateStore.getSnapshot,
  );
}
