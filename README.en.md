# Research Workbench 0.6.0

Research Workbench is a local research workspace. The desktop application, standalone CLI and NSIS installer are built from this public source tree. See [docs/HELP_051.md](docs/HELP_051.md) for usage and [docs/THIRD_PARTY_NOTICES.en.md](docs/THIRD_PARTY_NOTICES.en.md) for third-party notices. [中文构建说明](README.md).

## Windows prerequisites

- Node.js compatible with locked Vite 7.3.8: `^20.19.0 || >=22.12.0`, npm and this repository's `package-lock.json`. TypeScript is locked to 5.9.3; Tauri CLI and its Windows x64 package are locked to 2.12.6.
- A Windows MSVC Rust toolchain, Visual Studio C++ Build Tools and Windows SDK. Confirm the actual host with `rustc -vV`. These instructions cover `x86_64-pc-windows-msvc`; verify other architectures separately.
- Locked Cargo/npm dependencies and the real NSIS tools and plugins. `useLocalToolsDir=true` requires bundler tools for the new target directory. A registry cache alone does not establish offline readiness.
- WebView2 Runtime on the destination machine: the configuration uses `webviewInstallMode.type=skip`.

Run all commands from the repository root. Confirm a dedicated working directory, disk space and a resource budget first. Replace `$work` below with a verified, authorized directory, separate from daily data and previous tasks.

```powershell
$ErrorActionPreference = 'Stop'
$work = 'D:\rwb-build-060' # Replace with a verified dedicated directory
if (!(Test-Path -LiteralPath $work -PathType Container)) { throw 'Prepare and verify the dedicated working directory first' }
$env:TEMP = Join-Path $work 'tmp'
$env:TMP = $env:TEMP
$env:CARGO_TARGET_DIR = Join-Path $work 'target'
New-Item -ItemType Directory -Path $env:TEMP -Force | Out-Null
$env:CARGO_NET_OFFLINE = 'true'
$env:npm_config_offline = 'true'
```

Keep the verified, usable `CARGO_HOME`; do not replace it with an empty cache. If npm dependencies are absent, run the following only after confirming a complete offline cache and Windows optional platform packages:

```powershell
npm ci --offline --ignore-scripts --no-audit --no-fund
if ($LASTEXITCODE -ne 0) { throw 'Offline npm dependency preparation failed' }
node node_modules/esbuild/bin/esbuild --version
if ($LASTEXITCODE -ne 0) { throw 'esbuild platform binary unavailable; review and prepare the actual offline dependencies' }
node node_modules/@tauri-apps/cli/tauri.js build --help
if ($LASTEXITCODE -ne 0) { throw 'Local Tauri CLI is not runnable' }
```

The root package has no npm installation lifecycle scripts. The lock marks `esbuild` and macOS-only `fsevents` as having installation scripts. These preparation commands disable lifecycle scripts and check the Windows esbuild binary. Skipped scripts or missing platform packages do not establish readiness. No `npx`, global Tauri CLI or temporary download is used.

## Prepare the actual CLI sidecar

`bundle.conf.json` retains `../release-inputs/research-workbench-cli`. It comes from the public `crates/research-cli` crate and provides read-only MCP and task execution after the desktop application exits. The desktop does not require it as a startup subprocess, but it is an actual dependency of this release configuration. Do not substitute an empty file or old EXE, or remove `externalBin` to hide the missing dependency.

Resolve locked dependencies and build only the CLI first. This neither builds the frontend nor separately prebuilds the desktop EXE.

```powershell
$ErrorActionPreference = 'Stop'
if ([string]::IsNullOrWhiteSpace($env:CARGO_TARGET_DIR)) { throw 'Set a dedicated CARGO_TARGET_DIR first' }
$rustInfo = rustc -vV
if ($LASTEXITCODE -ne 0) { throw 'Rust toolchain is not runnable' }
$hostLine = @($rustInfo | Where-Object { $_ -match '^host: ' })
if ($hostLine.Count -ne 1) { throw 'Cannot determine the actual Rust host' }
$triple = $hostLine[0].Substring(6).Trim()
if ($triple -ne 'x86_64-pc-windows-msvc') { throw 'These steps cover Windows x64 MSVC; verify other targets first' }
cargo metadata --frozen --format-version 1 --filter-platform $triple | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'Frozen offline Cargo resolution failed' }
cargo build --frozen --release -p research-cli --bin research-workbench-cli --target $triple
if ($LASTEXITCODE -ne 0) { throw 'CLI build failed' }
$cli = Join-Path $env:CARGO_TARGET_DIR "$triple\release\research-workbench-cli.exe"
if (!(Test-Path -LiteralPath $cli -PathType Leaf) -or (Get-Item -LiteralPath $cli).Length -eq 0) { throw 'Actual CLI artifact missing or empty' }
New-Item -ItemType Directory -Path 'release-inputs' -Force | Out-Null
$staged = Join-Path (Get-Location).Path "release-inputs\research-workbench-cli-$triple.exe"
[System.IO.File]::Copy($cli, $staged, $false) # Refuse to overwrite an existing destination
if ((Get-FileHash -LiteralPath $cli -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath $staged -Algorithm SHA256).Hash) { throw 'Staged CLI hash mismatch' }
```

Tauri `externalBin` inputs use a target-triple suffix. The Windows x64 input above is `release-inputs/research-workbench-cli-x86_64-pc-windows-msvc.exe`; Tauri removes the suffix from the installed CLI name. Verify the current local CLI and final installation before confirming the actual installed location. Record the source manifest, Cargo/npm lock hashes, CLI command, exit code and binary SHA256.

## The single formal packaging entry

After the actual sidecar, locked dependencies, NSIS tools, disk space and resource budget pass, execute once:

```powershell
$ErrorActionPreference = 'Stop'
$beforeCargo = (Get-FileHash -LiteralPath 'Cargo.lock' -Algorithm SHA256).Hash
$beforeNpm = (Get-FileHash -LiteralPath 'package-lock.json' -Algorithm SHA256).Hash
npm run bundle
if ($LASTEXITCODE -ne 0) { throw 'Formal packaging failed; preserve output and investigate before retrying' }
if ($beforeCargo -ne (Get-FileHash -LiteralPath 'Cargo.lock' -Algorithm SHA256).Hash) { throw 'Cargo.lock changed' }
if ($beforeNpm -ne (Get-FileHash -LiteralPath 'package-lock.json' -Algorithm SHA256).Hash) { throw 'package-lock.json changed' }
```

`bundle` runs local `tauri build --config src-tauri/bundle.conf.json --bundles nsis`. The merged `beforeBuildCommand` runs `npm run build` once: `tsc -b`, `scripts/clean-dist.mjs`, then `vite build`. Do not prebuild the frontend before formal packaging. The desktop uses the Tauri CLI's default build features; the entry does not add `--all-features`. Do not add `-- --locked` until local CLI Cargo argument forwarding is verified; retain offline settings and pre/post lock hashes.

The CLI release artifact is under `$env:CARGO_TARGET_DIR\x86_64-pc-windows-msvc\release`. Without an explicit desktop `--target`, desktop release outputs normally reside under `$env:CARGO_TARGET_DIR\release`, with NSIS under `bundle\nsis`. Use actual CLI output and files as evidence, and record the final EXE, installer and installed-file hashes.

## Configuration and development

The release version is `0.6.0`, with identifier `org.researchworkbench.desktop`. NSIS retains `currentUser`, `zlib`, Simplified Chinese and English; application, installer and uninstaller use `icons/icon.ico`. All 196 resource mappings retain LICENSE, three license indexes, bilingual notices and license texts in their actual directory layout. Mapping configuration does not replace verification of installed paths, contents or a license page.

- `npm run dev`: start Vite development service.
- `npm run tauri -- dev`: start desktop development through the local Tauri CLI.
- `npm run build`: build the frontend independently; formal packaging invokes it through the hook.
- `npm run bundle`: the sole formal NSIS packaging entry.

The public snapshot omits the old private management scripts and root `tests/*.test.mjs`, so clean, repo, docs, lint, version, release, desktop and test aliases pointing to them are removed. Real Rust unit tests remain in the crates and may be run by their specific names in an isolated environment; this entry fix does not add or replace them. Check versions in `package.json`, the `package-lock.json` root package, `src-tauri/tauri.conf.json` and `src-tauri/Cargo.toml`. Core/Agent/CLI crate versions are currently `0.1.0` and need not equal the desktop release version.

These instructions and entry changes do not establish passing new CLI/desktop/NSIS builds, installation or upgrade checks, the three Core tests, or 47 CLI / 20 IPC regressions. Preserve failures when offline dependencies or tools are missing; prepare actual dependencies before scheduling formal packaging.

The public `research-agent/Cargo.toml` also declares four `test-fixtures` fixture bin sources and a `live_agent` example omitted from this snapshot. The release commands above do not select these features or examples; actual `cargo metadata` handling still needs verification. Do not use `--all-features`, build these examples, or claim complete test-source closure. This minimal entry patch preserves Cargo files and does not restore the missing files.
