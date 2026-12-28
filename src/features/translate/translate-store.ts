// Translation settings and the list of services, shared by the reader's translation window
// and the settings panel: a change in the panel reaches an open reader at once. `call` is
// injected; the instance bound to the desktop lives in `translate-service.ts`.
import type { Row } from "../../shared/api.ts";
import { latestOnly } from "../../shared/contracts.ts";
import {
  providerOptions,
  storedSettingValue,
  translateSettingKey,
  translateSettings,
  type ProviderOption,
  type SettingValue,
  type TranslateSettings,
} from "./translate-state.ts";
import type { CoreCall } from "./translate-runner.ts";

export type TranslateSnapshot = {
  settings: TranslateSettings;
  settingsLoaded: boolean;
  settingsError: string;
  translators: ProviderOption[];
  dictionaries: ProviderOption[];
  providersLoaded: boolean;
  providersLoading: boolean;
  providersError: string;
  /** Storage, cost and privacy notice of `providers.list`. */
  providersNotice: string;
  /**
   * A service the user picked in the translation window. It is used until the application
   * closes or the default service changes; "" follows the default.
   */
  sessionProvider: string;
};

function message(error: unknown) {
  return typeof error === "string"
    ? error
    : error instanceof Error
      ? error.message
      : String(error ?? "");
}

export function createTranslateStore(
  call: CoreCall,
  given: {
    /** Called after a setting was stored, e.g. to tell the rest of the application. */
    onSaved?: (key: string, value: SettingValue) => void;
    /** The clock, in milliseconds; tests pass their own. */
    now?: () => number;
  } = {},
) {
  const options = { now: Date.now, ...given };
  const keys = new Set(Object.values(translateSettingKey));
  let raw: Row = {};
  let snapshot: TranslateSnapshot = {
    settings: translateSettings(raw),
    settingsLoaded: false,
    settingsError: "",
    translators: [],
    dictionaries: [],
    providersLoaded: false,
    providersLoading: false,
    providersError: "",
    providersNotice: "",
    sessionProvider: "",
  };
  const listeners = new Set<() => void>();
  const settingsGuard = latestOnly(),
    providersGuard = latestOnly();
  /** Reads of the settings that have not returned yet. */
  let reading = 0;
  /** When the list of services was last read. */
  let providersAt = 0;

  function update(patch: Partial<TranslateSnapshot>) {
    snapshot = { ...snapshot, ...patch };
    for (const listener of [...listeners]) listener();
  }
  function applyRaw(next: Row, patch: Partial<TranslateSnapshot> = {}) {
    const previous = snapshot.settings.provider;
    raw = next;
    const settings = translateSettings(raw);
    update({
      ...patch,
      settings,
      // A choice made for the old default does not outlive it.
      sessionProvider:
        settings.provider === previous ? snapshot.sessionProvider : "",
    });
  }

  /** Reads the settings from Core. A failure keeps what was known and is reported. */
  async function loadSettings() {
    const ticket = settingsGuard.next();
    reading += 1;
    try {
      const all: Row = (await call("settings.get")) || {};
      if (!settingsGuard.isCurrent(ticket)) return;
      const own: Row = {};
      for (const key of keys) if (key in all) own[key] = all[key];
      applyRaw(own, { settingsLoaded: true, settingsError: "" });
    } catch (error) {
      if (settingsGuard.isCurrent(ticket))
        update({ settingsError: message(error) });
    } finally {
      reading -= 1;
    }
  }

  /**
   * Reads the services. The translation window and the panel show who is ready. With
   * `maxAgeMs` a list read less than that long ago is kept, so that opening the window
   * for one selection after another does not ask every time.
   */
  async function loadProviders(maxAgeMs = 0) {
    if (
      maxAgeMs > 0 &&
      snapshot.providersLoaded &&
      !snapshot.providersError &&
      options.now() - providersAt < maxAgeMs
    )
      return;
    const ticket = providersGuard.next();
    update({ providersLoading: true });
    try {
      const listing: Row = (await call("providers.list")) || {};
      if (!providersGuard.isCurrent(ticket)) return;
      providersAt = options.now();
      update({
        translators: providerOptions(listing, "translate"),
        dictionaries: providerOptions(listing, "dictionary"),
        providersNotice: String(listing.notice || ""),
        providersLoaded: true,
        providersLoading: false,
        providersError: "",
      });
    } catch (error) {
      if (providersGuard.isCurrent(ticket))
        update({ providersLoading: false, providersError: message(error) });
    }
  }

  /** Stores one setting. Rejects with Core's message; nothing changes in that case. */
  async function save<K extends keyof TranslateSettings>(
    field: K,
    value: TranslateSettings[K],
  ) {
    const stored = storedSettingValue(field, value);
    await call("settings.set", stored);
    // A read that started earlier may still carry the previous value: it is dropped and,
    // so that the other settings it would have brought are not lost, asked again.
    const reread = reading > 0;
    settingsGuard.cancel();
    applyRaw({ ...raw, [stored.key]: stored.value });
    options.onSaved?.(stored.key, stored.value);
    if (reread) void loadSettings();
  }

  return {
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    getSnapshot: () => snapshot,
    loadSettings,
    loadProviders,
    save,
    /** Uses a service for the following translations without changing the default. */
    chooseProvider(id: string) {
      update({
        sessionProvider: id && id !== snapshot.settings.provider ? id : "",
      });
    },
    /** The service the next translation uses. */
    activeProvider: () =>
      snapshot.sessionProvider || snapshot.settings.provider,
  };
}
export type TranslateStore = ReturnType<typeof createTranslateStore>;
