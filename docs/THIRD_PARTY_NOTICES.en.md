# Third-party notices: independent production input candidate

[中文](THIRD_PARTY_NOTICES.md) · English

This candidate uses the 476 I22 source files and 92 verified dist files in I23 as its baseline. This edit replaces the source PNG/ICO and existing dist brand PNG and adds the approved original SVG; changes and byte bindings are recorded in the current candidate manifest. The admitted 195-file input includes 190 license texts, three indexes, the Chinese notice and bundle configuration. Adding this English mirror produced 195 runtime resources: the texts, indexes and both notices. Including the root LICENSE brings the current resource map to 196 entries. Configuration remains a build input. The rights holder has approved MITNA-1.0 for this candidate's owned code, documentation and prompts, with copyright attribution 2026 Leestars21 and publisher researchworkbench. publicAdmission=false; public hosting and release remain unapproved.

## Dependency evidence

The 313 paths and versions in the [Node index](../configs/node-dependency-licenses.json) match package-lock.json. The 309 observed identities in the [Rust index](../configs/rust-dependency-licenses.json) match the 552 registry records in Cargo.lock, SHA-256 4290398d328ecf2fc61262fdf89a79a17f2e9b54bde519d4d2a1718808b9b5e7. Index references to older build logs, executables, source vectors and tools are historical evidence. No new release build has occurred. Future builds that observe additional dependencies require further provenance and license review; this observed union is not a complete distribution inventory for all platforms.

All 190 [license texts](licenses/) retain admitted bytes. Five excluded historical versions are absent. Upstream index paths describe provenance. Dependencies, targets, toolchains and caches were not copied.

## Native assets and installation

[WebView2 SDK metadata](../configs/webview2-sdk-license.json) references the [SDK license](licenses/Microsoft-WebView2-SDK-1.0.3800.47-LICENSE.txt). SDK and static-loader evidence does not establish that a target has the Runtime. NSIS uses skip, requiring a compatible pre-existing Runtime on the offline installation target. Installer behavior is unvalidated.

[NSIS 3.13 COPYING](licenses/NSIS-3.13-COPYING.txt) retains admitted bytes. Tool version, executable and plugin binding is still required before packaging. The icon uses the original pink-and-white starlight bookmark design approved by Lee. The original `src-tauri/icons/research-workbench.svg` is 859 bytes with SHA-256 `A39055C34ABF0E7CA343870F1DFA23759C4D3FB8F1DEBAFCEED5E1876EB6ED53` and is preserved byte for byte. Transparent PNGs at 16, 24, 32, 48, 64, 128 and 256 px and an ICO retaining all seven sizes were rendered offline with local QtSvg. Byte identity with the Cloud render package is not claimed. The source brand PNG/ICO and existing dist brand PNG have been replaced together; dist retains its existing reference path and was not rebuilt. The original icon uses the confirmed project public attribution `2026 Leestars21`.

## Release state

The CLI sidecar, GUI release executable and NSIS installer have not been built and bound to this candidate. Older executables are not current artifacts. Future binding must include the unique manifest, locks, production protocol feature, actual commands, exit codes, pre/post input hashes and final artifact SHA-256. Notices retain their source layout in the installed resource map so relative links resolve. Licensing and public attribution for owned materials are confirmed. The approved original icon has been integrated locally into this candidate; final publication still requires separate approval.

## Project license and attribution

The copyright attribution for owned code, documentation and prompts is **Copyright (c) 2026 Leestars21**. The publisher remains **researchworkbench**. These owned materials use the **MIT + NO ANTHROPIC License (MITNA-1.0)** in the root [LICENSE](../LICENSE), identified as `LicenseRef-MITNA-1.0`. This is a source-available license with entity and processing-tool restrictions. It does not meet the OSI Open Source Definition and must not be described as ordinary MIT or MIT-0.

The root LICENSE uses the complete text from Learnmore-smart/mitna commit `8aa90e8bf7b7dfa25a3311cc9b0eb29ea1aeee5c`, with only the template copyright name replaced by the confirmed `2026 Leestars21`. It applies to owned materials that the rights holder may license. Third-party code, data, SDKs, license texts and notices retain their upstream licenses, copyrights, grants and recipient rights. MITNA exclusions and flow-down do not add restrictions to those independent third-party portions. The original icon uses the confirmed project public attribution. Its original SVG and local derived assets are bound above and in the current candidate manifest; actual distribution-resource binding still requires verification against specific artifacts.

JSZip 3.10.2 uses its explicitly permitted MIT option; the [complete dual-license text](licenses/npm-jszip-3.10.2-LICENSE.markdown.txt) is preserved. The `MIT AND Zlib` obligations for pako 1.0.11 and other AND expressions must all be retained. Legacy slash expressions are not automatically treated as OR. CC-BY-4.0 data included in a distribution still requires applicable attribution, license links and change indications; its distribution membership was not revalidated in this edit.

Existing Anthropic Messages protocol support remains in place. That interface capability does not grant rights to process this project's MITNA-covered source, documentation, prompts, schemas or derived materials through entities or tools excluded by Section 2. Actual request contents and routing must be assessed under Section 2.

## MPL-2.0 corresponding source and obligations

The versions below come from the current Rust license index; their archive checksums match the corresponding Cargo.lock entries. Upstream Source Code Form can be obtained through the standard crates.io archive addresses and checked against the SHA-256 checksums in Cargo.lock. These addresses were not tested online or downloaded in this edit. They do not establish that complete corresponding source has been supplied for any unbuilt distribution.

| Covered Software | Corresponding version | Upstream source archive address |
| --- | --- | --- |
| cssparser-macros | 0.7.1 | [cssparser-macros-0.7.1.crate](https://static.crates.io/crates/cssparser-macros/cssparser-macros-0.7.1.crate) |
| cssparser | 0.37.0 | [cssparser-0.37.0.crate](https://static.crates.io/crates/cssparser/cssparser-0.37.0.crate) |
| dtoa-short | 0.3.5 | [dtoa-short-0.3.5.crate](https://static.crates.io/crates/dtoa-short/dtoa-short-0.3.5.crate) |
| option-ext | 0.2.0 | [option-ext-0.2.0.crate](https://static.crates.io/crates/option-ext/option-ext-0.2.0.crate) |
| selectors | 0.38.0 | [selectors-0.38.0.crate](https://static.crates.io/crates/selectors/selectors-0.38.0.crate) |

Full MPL-2.0 texts are preserved in the [Rust index licenseFiles](../configs/rust-dependency-licenses.json) and the [selectors license text](licenses/rust-selectors-0.38.0-LICENSE.txt). Covered source and its modifications remain under MPL-2.0; the root MITNA license does not restrict recipients' rights in that source. MPL Sections 3.1–3.4 require preserving source licensing and notices. When distributing Executable Form, recipients must be informed how to obtain the actual corresponding Source Code Form by reasonable means in a timely manner, for no more than the cost of distribution to the recipient. Modified covered source requires the actual modified source for that version; links to unmodified upstream archives alone do not satisfy that obligation.

This candidate has completed local license, attribution and original brand-resource corrections and has no executable distribution. The root LICENSE is configured in src-tauri/bundle.conf.json with resource destination LICENSE. The ../LICENSE links from both notices resolve under this configured layout. Actual installed resources and legal texts still require verification against specific distribution artifacts. The actual distribution dependency closure, covered-source modification status, archive availability and final artifact binding require verification against specific artifacts.
