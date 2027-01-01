<p align="center">
  <img src="src-tauri/icons/research-workbench.svg" width="76" height="76" alt="">
</p>

<h1 align="center">Research Workbench</h1>

<p align="center">
  <strong>Read the paper. Check the code. Trace the evidence.</strong><br>
  Keep papers, code and notes in one local project. Follow citations in answers to PDF pages and lines of code.
</p>

<p align="center">
  <a href="README.md">中文</a> · <a href="#download-and-setup">Download &amp; setup</a> · <a href="#first-steps">First steps</a> · <a href="docs/PROJECTS.md">Projects (中文)</a> · <a href="docs/RELEASE_NOTES_0.7.0.en.md">0.7.0 release notes</a>
</p>

<p align="center">Windows x64 · 0.7.0 source candidate · Installer not yet released</p>

## Start with a research question

> The paper says the training and test sets were split by patient. Does the code use patient IDs or visit IDs?

**Fictional example.** Suppose the paper says each patient belongs to one set, but the script groups by `visit_id`. After checking both citations, you have a concrete follow-up question. Can two visits by the same patient land in different sets?

- **Explore a topic** — Choose a research role in Literature Discovery, start a search and review candidate papers and analyses.
- **Read a paper closely** — Select a PDF passage and add it to a note or send it to the Agent with a question.
- **Compare studies** — Select papers in the library. In Research Analysis → Evidence Matrix, define fields such as population and split method, then check extracted values against the excerpts.
- **Check an implementation** — Link a paper, import a local code folder and choose which materials to ask about.

## Download and setup

**Windows x64** · Version 0.7.0 is in preparation. Check the version and assets on [GitHub Releases](https://github.com/Leestars21/research-workbench/releases). Windows installers use NSIS (.exe). The source ZIP contains no installer.

### Run from source

Install WebView2 Runtime, Node.js (20.x from 20.19, or 22.12 and later), npm, stable Rust (MSVC x64), Visual Studio C++ Build Tools and the Windows SDK.

Choose **Code → Download ZIP** on GitHub and extract the archive, or clone the repository. Open PowerShell in the folder containing `package.json` and run these commands in order. The first run usually needs internet access for npm and Cargo dependencies.

```powershell
npm ci
npm run tauri -- dev
```

This starts the desktop app in development mode. Running `npm run dev` alone starts only the frontend server.

## First steps

**Read a paper.** Press **Ctrl+O** to open a local PDF, select a sentence and choose Add to note (加入笔记). You can do this without Zotero or a model API key.

**Already use Zotero?** Keep Zotero Desktop running with its local API enabled. In Settings → Literature & Reading → Zotero & Library (Zotero 与文献库), check the address (usually `http://127.0.0.1:23119`), save and refresh collections. Click a paper title and choose an attachment.

### Choose a service for questions

Use a connected Agent or add your own OpenAI-compatible service.

1. Go to Settings → Agent & Models → API Services → Connections and choose Add custom service (添加自定义服务).
2. Enter the base URL, model name and any required API key. Save the connection and verify tool calling in Model Tests (模型测试).
3. Start a new local discussion. Open the model selector in the Agent input area and choose a provider and model under 问答后端. Review the materials and costs before sending.

### Read a paper alongside its code

1. **Link the paper.** Select it in the library and go to Research Projects & Notes → New project (新建项目). Enter the research question, check the paper count and save.
2. **Import the code.** Under Materials (资料), choose a folder (选择文件夹) and preview the import (查看导入预览). Check the file list and warnings, then confirm the copy. Reimport after changing the originals. The project Agent working directory applies to new tasks only. Setting it does not import files.
3. **Check the answer.** Under Discussion (讨论), enter the question, choose the materials and review the search results (检索并查看资料). Select 与 Agent 讨论已查看资料 to discuss them. Open citations to compare PDF pages and code lines. If a source is missing or has changed, check the version before citing the result.

### Local library and file imports

Switch to **Local library** beside the literature tab. Choose **Import literature file**, select a format and pick a UTF-8 file with up to 2 MiB and 100 parent records.

- **Zotero JSON / CSL JSON** supports API JSON, bundles with collection definitions and CSL JSON with Zotero item URIs. Reuse a stable identifier for each unscoped local library. Library identities on items, collection wrappers and nested collection data must agree.
- **RIS / BibTeX** supports common fields in .ris, .bib and .bibtex files. Specify a stable source library identifier and a revision for this batch. The two formats keep separate identities. Assign a stable number to a record missing its RIS ID or citation key. If no revision is available, you can explicitly accept version zero. Changes to content at the same revision block submission.

Choose **Preview again** after editing an identifier or revision. Correct duplicate manual IDs in the same form. For duplicate IDs supplied by the file, correct the source file first. Switching formats clears the file and confirmation.

Review identity, DOI candidates and field losses before confirming. Attachment references carry no files. Adding source tags and mapping or creating groups requires a separate confirmation. Each organization step saves independently. On conflict, reload to review completed changes.

### Export selected references

Select records on the current page, choose an output and open the export preview. RIS is the default. Switch between a bibliography, an in-text citation, RIS, BibTeX and CSL JSON in the open preview. The in-text citation combines the records into one cluster in selection order. Review the selection and field losses before copying plain text or choosing a folder to save a new file. File names are fixed. Existing files are preserved. Refresh to retry a cancelled preview. Check the result of any copy or save already sent to the system.

Choose APA 7, IEEE or Nature, a term locale and TXT, HTML or RTF. Both GB/T 7714 editions remain disabled until their CSL files are verified. Plain text loses superscripts, subscripts and italics. The host reads `CSL_TEXLIVE_ROOT` from the trusted launch environment. Use a trusted Windows TeX Live installation matching the bundled locks and protected from replacement. All three raw formats remain available without the engine or its assets. External citeproc-lua 0.3.0 uses MIT. Citation Style Language styles and locales use CC BY-SA 3.0.

### Add, read and summarize a PDF

Choose **Import web capture** in the toolbar and open a saved `.rwb-capture.json` file (up to 256 KiB). Review missing fields and conflicts, choose a title if needed, and confirm. Records from different sources keep separate identities even when they share a DOI. Imports leave Zotero unchanged.

You can also select a title in **Local library** and choose **Add PDF to this paper**.

1. **Choose a source.** Select a local PDF. For a web capture saved in this workspace, choose **View web PDF sources** and select an eligible same-origin HTTPS link. Check permission to save a copy before approving retrieval and preview. The request allows up to three same-origin redirects within 30 seconds. You can choose a local file if no eligible link is available.
2. **Confirm the version.** Check the paper, source, page count and SHA-256 digest. The limits are 50 MiB and 200 pages. The workspace stores a managed copy and leaves the local original in place. Different content creates a new version.
3. **Open an attachment.** Select the title and choose **View details and attachments**. You can cancel the separate MinerU cache check. If several PDFs are available and none is preferred, choose **Select an attachment to read**, select the version and confirm. Periodic checks of managed PDFs pause while the reader is hidden or unfocused. An overdue check runs on return.
4. **Request a summary.** Selecting the summary option during import queues a request for review. In the PDF dialog, review the pending PDF, text scope and model before approving transmission. Paid API calls require a separate cost confirmation. Use **Stop this summary** to stop generation.

After editing a summary, save the changes or explicitly discard them before copying, exporting, saving a note or writing to Zotero. A failed save keeps the draft. Switching summaries, plugin notes or papers stops pending delivery. Returning to the original version requires a new action.

Save selected fragment accepts text and citations only within one current answer's Markdown body and generation attempt. Selections spanning answers, provenance, controls or structured artifacts are rejected. A newly completed and saved answer can be saved as a note without reloading the discussion. Native project questions require the current project's material scope. No attached materials and unsupported scopes are rejected before cost confirmation, keeping the question draft. Changing the project or material scope during confirmation or catalog preparation requires a fresh review before sending.

Progressive project and paper questions verify the original sources and run receipts when generation ends. Browsing another project or discussion does not skip verification. Failed verification or an unconfirmed original workspace, discussion or run binding preserves a partial answer marked interrupted. The visible project keeps its own draft and feedback. Completion events that arrive before the send receipt are verified against the original run, preserving the merged completion metadata.

External MCP reading remains disabled. The Tools menu offers status and revocation controls.

The `localLibrary.export.preview` API returns a RIS, BibTeX or CSL JSON preview and conversion losses for selected local record IDs. It writes no files. Workspace backups include confirmed managed PDF copies. External originals require separate backups.

## FAQ

**Does data leave my computer?** The database, notes and imported copies stay in your local workspace. Online searches contact external sources. Remote models may receive your question and relevant materials, and charges may apply. Check the file list, permissions and service terms before using unpublished data. See [Storage and migration](docs/DATA_STORAGE.md) (Chinese).

**Why does the matrix say “insufficient sources” (来源不足)?** Check that the full text is searchable and inspect the original paper. The study may still have reported the information.

**What happens to current data if restore preparation fails?** Restore keeps a complete initial backup and creates a separate complete snapshot after acquiring the write lock, including the latest commits. The initial backup remains available. If snapshot or manifest preparation fails, the current database is not replaced and incomplete directories stay out of the backup list. Restoring a locked snapshot by its path also requires a valid manifest and a true destination-lock flag, so incomplete snapshots are rejected. See [Backup, migration and restore](docs/DATA_STORAGE.md#备份迁移与恢复) (Chinese).

## Development and contributions

When reporting a problem, include the version, steps to reproduce it and a redacted example. Remove credentials and private material. The [user guide](docs/HELP_051.md) is labeled 0.5.4, so some controls may differ in the current version.

<details>
<summary>Build a Windows x64 installer</summary>

Prepare the npm dependencies, NSIS tools and plugins. Run the following from the repository root, continuing only after each step succeeds. The copy stops if the CLI file already exists. Check its version before proceeding.

```powershell
$ErrorActionPreference = 'Stop'
$triple = 'x86_64-pc-windows-msvc'
cargo build --locked --release -p research-cli --bin research-workbench-cli --target $triple --target-dir target
if ($LASTEXITCODE -ne 0) { throw 'CLI build failed' }
New-Item -ItemType Directory -Force release-inputs | Out-Null
[IO.File]::Copy("$PWD\target\$triple\release\research-workbench-cli.exe", "$PWD\release-inputs\research-workbench-cli-$triple.exe", $false)
npm run bundle
```

Packaging builds the frontend automatically. Use the default feature set because some test and example files are absent from the public snapshot. The installer excludes WebView2 Runtime.

</details>

## License

Owned project code, documentation and prompts use [MITNA-1.0](LICENSE), a source-available license with restrictions on eligible users. It is not OSI-approved. Third-party portions retain their upstream licenses. Review the full terms and [third-party notices](docs/THIRD_PARTY_NOTICES.en.md) before use, modification or redistribution.

## Connection information and model receipts

Open Settings → Connection Diagnostics → Agent Connection → Connection Details to inspect the connection-reported type and full model directory. Model options retain both the display name and exact model ID, including routing prefixes. Model and Reasoning → Sources and Recent Execution Configuration separates requested, sent and service-confirmed models and reasoning levels. Missing values remain unknown; historical receipts do not confirm the current connection.

The default supplier identity, costs and quota source remain unverified without reliable evidence. A connection mode or account type does not establish a supplier or consumption of subscription quota; ChatGPT subscriptions and API quota are managed separately. These displays do not change routes, cost consent or sessions, or trigger discovery, inference or automatic switching.

### Explicit model directory refresh

Model and Reasoning in the Agent pane and Refresh Available Models in Settings share an explicit refresh for the current connection. It reads model metadata only, without connecting to another backend or sending inference. Successful results reach both entries; concurrent refreshes share one request sequence, and late results from a different workspace, Agent or connection are discarded.

An empty or unavailable directory never replaces the selected ID with a default or another model. If a successful directory omits that ID, the selection remains visible as unverified and existing send validation still applies. Review the directory and choose explicitly. Directory entries do not establish supplier identity, successful inference or a billing source.

### Agent text limit per send

The Agent measures the raw text in UTF-8 bytes. Text above 131,072 bytes is rejected before serialization, sending or sent-budget accounting, with the size diagnostic preserved; text exactly at the limit remains subject to the existing checks. The complete-input character budget still applies independently. Unknown network or transport failures keep their existing unconfirmed handling without an automatic resend.
