# Research Workbench 0.7.0

English · [中文](RELEASE_NOTES_0.7.0.md) · [Back to README](../README.en.md)

**Unreleased source candidate.** This version has no verified installer yet. Installation, upgrades and native desktop workflows still need validation.

## Import and reading

- Import Zotero JSON, CSL JSON, RIS or BibTeX into the local library. Review source IDs, revisions and field losses. Records from different sources retain separate identities even if they share a DOI. Correct duplicate manual IDs in place and preview again.
- Attach a local PDF or select an eligible same-origin HTTPS PDF from a web capture saved in the current workspace. Retrieval, saving a copy and sending text to a model require separate confirmations.
- Choose **View details and attachments** to open a specific version. Content checks preserve the link to historical versions. Periodic checks pause when the window is hidden or loses focus. With several attachments, you can cancel the initial MinerU cache prompt before choosing a PDF to read.

## Citations and summaries

- Preview, copy or export selected records to new RIS, BibTeX or CSL JSON files. APA 7, IEEE and Nature formatting require a local TeX Live installation that matches the pinned files. All three raw formats remain available without the engine. Both GB/T 7714 editions remain disabled.
- Summary requests are tracked per attachment. Review the text layer, version, model and applicable cost permissions before sending. You can stop the current summary. Press Escape to close the capture dialog after an empty queue check. Escape leaves an active request running.
- Refresh the current connection’s model list from settings or the model selector. Review the selected, sent and service-confirmed model separately. External MCP reading remains disabled.

## Workspace and release resources

The workspace uses schema 8. Back up the workspace before upgrading and keep separate backups of external originals. See [data storage and migration](DATA_STORAGE.md) (Chinese) and the [previous release notes](RELEASE_NOTES_0.6.1.en.md).

The build fingerprints in the [third-party notices](THIRD_PARTY_NOTICES.en.md) refer to an earlier version. This candidate keeps the 196 licensing and notice resources and adds the local formatting script `runtime/render.lua`. Users supply the external TeX Live engine, styles and locales locally. The candidate Cargo.lock SHA-256 is `a5e8758d3bfb86e107b726dd77f5a0d72664036eecbe287969f38d4e682c8c37`.
