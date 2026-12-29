# Research Workbench 0.6.0

Research Workbench 是本地科研工作站。桌面程序、独立 CLI 和 NSIS 安装器从本仓库的公开源码构建。使用说明见 [docs/HELP_051.md](docs/HELP_051.md)，第三方许可见 [docs/THIRD_PARTY_NOTICES.md](docs/THIRD_PARTY_NOTICES.md)。[English build instructions](README.en.md)。

## Windows 构建依赖

- Node.js 满足锁定的 Vite 7.3.8 要求：`^20.19.0 || >=22.12.0`；使用 npm 和本仓库 `package-lock.json`。TypeScript 锁定为 5.9.3，Tauri CLI 及 Windows x64 平台包锁定为 2.12.6。
- Rust Windows MSVC 工具链、Visual Studio C++ Build Tools 和 Windows SDK；先以 `rustc -vV` 确认真实 host。下面步骤面向 `x86_64-pc-windows-msvc`，其他架构需另行核实工具和产物。
- 构建需要 Cargo 锁定依赖、npm 锁定依赖及 NSIS 工具和插件。`useLocalToolsDir=true` 的新 target 需要自己的打包工具；只有 registry 缓存不能证明离线打包可用。
- 配置使用 `webviewInstallMode.type=skip`，目标机器需要已有 WebView2 Runtime。

所有命令在仓库根目录执行。正式构建前确认独立工作目录、空间和资源预算；以下示例的 `$work` 必须替换为已核实的专用目录，不指向日用数据或旧任务目录。

```powershell
$ErrorActionPreference = 'Stop'
$work = 'D:\rwb-build-060' # 替换为已核实、获准使用的独立目录
if (!(Test-Path -LiteralPath $work -PathType Container)) { throw '先准备并核实独立工作目录' }
$env:TEMP = Join-Path $work 'tmp'
$env:TMP = $env:TEMP
$env:CARGO_TARGET_DIR = Join-Path $work 'target'
New-Item -ItemType Directory -Path $env:TEMP -Force | Out-Null
$env:CARGO_NET_OFFLINE = 'true'
$env:npm_config_offline = 'true'
```

保留已核实可用的 `CARGO_HOME`，不创建空缓存替代。依赖尚未安装时，只有完整 npm 离线缓存和 Windows 可选平台包已确认后，才执行：

```powershell
npm ci --offline --ignore-scripts --no-audit --no-fund
if ($LASTEXITCODE -ne 0) { throw 'npm 离线依赖准备失败' }
node node_modules/esbuild/bin/esbuild --version
if ($LASTEXITCODE -ne 0) { throw 'esbuild 平台二进制不可用；先审查并准备真实离线依赖' }
node node_modules/@tauri-apps/cli/tauri.js build --help
if ($LASTEXITCODE -ne 0) { throw '本地 Tauri CLI 不可运行' }
```

根包没有 npm 安装生命周期脚本。锁文件中 `esbuild` 和 macOS 的 `fsevents` 标有安装脚本；上述准备步骤禁用生命周期，并检查 Windows 实际需要的 esbuild 二进制。不得将安装脚本被跳过或平台包缺失解释为依赖齐备。此处不使用 `npx`、全局 Tauri CLI 或临时下载。

## 准备真实 CLI sidecar

`bundle.conf.json` 保留 `../release-inputs/research-workbench-cli`。它来自公开的 `crates/research-cli`，提供只读 MCP 和桌面退出后的任务执行；不是桌面程序启动所必需的子进程，但属于当前发行配置的实际打包依赖。不能用空文件或旧 EXE 代替，也不能通过删除 `externalBin` 隐去它。

先解析锁定依赖，再仅构建 CLI。此步骤不编译前端，也不预先单独构建桌面 EXE。

```powershell
$ErrorActionPreference = 'Stop'
if ([string]::IsNullOrWhiteSpace($env:CARGO_TARGET_DIR)) { throw '先设置独立 CARGO_TARGET_DIR' }
$rustInfo = rustc -vV
if ($LASTEXITCODE -ne 0) { throw 'Rust 工具链不可运行' }
$hostLine = @($rustInfo | Where-Object { $_ -match '^host: ' })
if ($hostLine.Count -ne 1) { throw '不能确定真实 Rust host' }
$triple = $hostLine[0].Substring(6).Trim()
if ($triple -ne 'x86_64-pc-windows-msvc') { throw '当前步骤仅核对 Windows x64 MSVC；先核实其他目标' }
cargo metadata --frozen --format-version 1 --filter-platform $triple | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'Cargo 锁定离线解析失败' }
cargo build --frozen --release -p research-cli --bin research-workbench-cli --target $triple
if ($LASTEXITCODE -ne 0) { throw 'CLI 构建失败' }
$cli = Join-Path $env:CARGO_TARGET_DIR "$triple\release\research-workbench-cli.exe"
if (!(Test-Path -LiteralPath $cli -PathType Leaf) -or (Get-Item -LiteralPath $cli).Length -eq 0) { throw '真实 CLI 产物缺失或为空' }
New-Item -ItemType Directory -Path 'release-inputs' -Force | Out-Null
$staged = Join-Path (Get-Location).Path "release-inputs\research-workbench-cli-$triple.exe"
[System.IO.File]::Copy($cli, $staged, $false) # 已有目标时拒绝覆盖
if ((Get-FileHash -LiteralPath $cli -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath $staged -Algorithm SHA256).Hash) { throw 'CLI 暂存摘要不一致' }
```

Tauri `externalBin` 的源文件使用目标三元组后缀：上述 Windows x64 文件为 `release-inputs/research-workbench-cli-x86_64-pc-windows-msvc.exe`；安装后的 CLI 名称由 Tauri bundler 去除目标后缀。核对当前本地 CLI 和最终安装结果后再确认实际安装位置。记录源码 manifest、Cargo/npm 锁文件摘要、CLI 命令、退出码和二进制 SHA256。

## 唯一正式打包入口

在真实 sidecar、锁定依赖、NSIS 工具、空间和资源预算全部通过后，执行一次：

```powershell
$ErrorActionPreference = 'Stop'
$beforeCargo = (Get-FileHash -LiteralPath 'Cargo.lock' -Algorithm SHA256).Hash
$beforeNpm = (Get-FileHash -LiteralPath 'package-lock.json' -Algorithm SHA256).Hash
npm run bundle
if ($LASTEXITCODE -ne 0) { throw '正式打包失败；保存实际输出，先查明原因' }
if ($beforeCargo -ne (Get-FileHash -LiteralPath 'Cargo.lock' -Algorithm SHA256).Hash) { throw 'Cargo.lock 发生漂移' }
if ($beforeNpm -ne (Get-FileHash -LiteralPath 'package-lock.json' -Algorithm SHA256).Hash) { throw 'package-lock.json 发生漂移' }
```

`bundle` 调用本地 `tauri build --config src-tauri/bundle.conf.json --bundles nsis`。合并后的 `beforeBuildCommand` 执行一次 `npm run build`，其流程是 `tsc -b`、`scripts/clean-dist.mjs`、`vite build`。无需在正式打包前再执行前端构建。桌面 crate 使用 Tauri CLI 的默认构建 features，入口不添加 `--all-features`。未确认本地 CLI 的 Cargo 参数透传前不固化 `-- --locked`；离线环境及构建前后摘要检查仍需保留。

CLI 的 release 产物位于 `$env:CARGO_TARGET_DIR\x86_64-pc-windows-msvc\release`。未传 `--target` 的桌面 release 产物通常位于 `$env:CARGO_TARGET_DIR\release`，NSIS 位于其 `bundle\nsis` 子目录；以本次 CLI 输出和实际文件为准，记录最终 EXE、安装器及安装后文件摘要。

## 配置与开发命令

版本为 `0.6.0`，标识符为 `org.researchworkbench.desktop`。NSIS 保留 `currentUser`、`zlib`、简体中文和英文；程序、安装器及卸载器使用 `icons/icon.ico`。196 项资源映射保留 LICENSE、三个许可索引、双语 notices 及许可文本的真实目录结构。映射配置不能代替安装后的路径、内容和许可页面验证。

- `npm run dev`：启动 Vite 开发服务。
- `npm run tauri -- dev`：使用本地 Tauri CLI 启动桌面开发流程。
- `npm run build`：单独检查前端构建；正式打包时由钩子执行。
- `npm run bundle`：唯一正式 NSIS 打包入口。

公开快照未包含原私有管理脚本及根 `tests/*.test.mjs`，因此删除指向它们的 clean、repo、docs、lint、version、release、desktop 和 test 别名。Rust crate 内仍有真实单元测试，可在独立环境按具体测试名运行；本次入口整改不新增或替代这些测试。版本核对读取 `package.json`、`package-lock.json` 根包、`src-tauri/tauri.conf.json` 和 `src-tauri/Cargo.toml`；Core/Agent/CLI 的 crate 版本当前是 `0.1.0`，不要求它们等于桌面发行版本。

公开构建说明和入口整改不代表新版 CLI、桌面 EXE、NSIS、安装升级、Core 三测试或 47 CLI / 20 IPC 回归已通过。离线依赖或实际工具缺失时保留失败证据，补齐真实依赖后再安排正式构建。

公开 `research-agent/Cargo.toml` 还声明了未包含在快照中的四个 `test-fixtures` fixture bin 源文件和 `live_agent` example。上面的 release 命令不启用这些 feature 或 example；实际 `cargo metadata` 的处理仍需核实。不要使用 `--all-features`、构建这些 example，或据此宣称完整测试源码已闭合。本次最小入口补丁保留 Cargo 文件原样，未恢复缺失文件。
