# Research Workbench 0.6.1

English · [中文](RELEASE_NOTES_0.6.1.md) · [Back to README](../README.en.md)

**Status: unreleased.** These notes describe changes in the 0.6.1 source candidate. No installer has been publicly released. Native desktop use, installation and upgrades, real-model calls, and saved content after closing and reopening still require separate validation.

This update improves answers, save status, and reading long notes.

- **Math and Markdown** — Distinguish formulas in streaming and completed answers. Keep unclosed formulas as text and label them when the answer finishes, so subsequent Markdown is not swallowed as math. Regeneration handles content using answer identities and retry boundaries.
- **Notifications and retries** — Ordinary and success notifications dismiss automatically, with the timer paused while hovered or focused. Errors and actions requiring attention retain controls for dismissal or resolution. Confirmed recovery clears outdated retry state.
- **Cleaner answers** — Put source counts and expandable source details in the existing action bar and reduce execution details beside successful answers. Inline citations and failure and retry information remain available.
- **Save status** — Show a stable “Generating” state during output. Mark the current answer as saved only after its content and receipt are confirmed written locally. Report failed writes, unconfirmed saves, and conflicts separately.
- **Scrolling in long notes** — Adjust the session-note container's flex and height constraints to improve mouse-wheel scrolling in editing and reading modes.

Local records cover the Windows x64 NSIS build and static artifact checks. The GUI and installer are bound to the 0.6.1 source candidate. The existing CLI sidecar was reused after a source-equivalence check; the CLI was not recompiled in this build. These records do not replace installation, upgrade, or native-use validation.

Owned project code, documentation, and prompts continue to use [MITNA-1.0](../LICENSE). Third-party portions retain their upstream licenses; see the [third-party notices](THIRD_PARTY_NOTICES.en.md).
