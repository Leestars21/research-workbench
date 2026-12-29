<p align="center">
  <img src="src-tauri/icons/research-workbench.svg" width="76" height="76" alt="">
</p>

<h1 align="center">Research Workbench</h1>

<p align="center">
  <strong>Read the paper. Check the code. Trace the evidence.</strong><br>
  Keep papers, code and notes in one local project. Follow citations in answers to PDF pages and lines of code.
</p>

<p align="center">
  <a href="README.md">中文</a> · <a href="#download-and-setup">Download &amp; setup</a> · <a href="#first-steps">First steps</a> · <a href="docs/PROJECTS.md">Projects (中文)</a>
</p>

<p align="center">Windows x64 · 0.6.0 source available · Installer not yet released</p>

## Start with a research question

> The paper says the training and test sets were split by patient. Does the code use patient IDs or visit IDs?

**Fictional example.** Suppose the paper says each patient belongs to one set, but the script groups by `visit_id`. After checking both citations, you have a concrete follow-up question. Can two visits by the same patient land in different sets?

- **Explore a topic** — Choose a research role in Literature Discovery, start a search and review candidate papers and analyses.
- **Read a paper closely** — Select a PDF passage and add it to a note or send it to the Agent with a question.
- **Compare studies** — Select papers in the library. In Research Analysis → Evidence Matrix, define fields such as population and split method, then check extracted values against the excerpts.
- **Check an implementation** — Link a paper, import a local code folder and choose which materials to ask about.

## Download and setup

**Windows x64** · Only source code is available for 0.6.0. Check [GitHub Releases](https://github.com/Leestars21/research-workbench/releases) for future builds. The Windows installer format is NSIS (`.exe`). The source ZIP contains no installer.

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

## FAQ

**Does data leave my computer?** The database, notes and imported copies stay in your local workspace. Online searches contact external sources. Remote models may receive your question and relevant materials, and charges may apply. Check the file list, permissions and service terms before using unpublished data. See [Storage and migration](docs/DATA_STORAGE.md) (Chinese).

**Why does the matrix say “insufficient sources” (来源不足)?** Check that the full text is searchable and inspect the original paper. The study may still have reported the information.

## Development and contributions

When reporting a problem, include the version, steps to reproduce it and a redacted example. Remove credentials and private material. The [user guide](docs/HELP_051.md) is labeled 0.5.4, so some controls may differ in 0.6.0.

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

[MITNA-1.0](LICENSE) is a source-available license with restrictions on eligible users. It is not OSI-approved. Review the full terms and [third-party notices](docs/THIRD_PARTY_NOTICES.en.md) before use, modification or redistribution.
