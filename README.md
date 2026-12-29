<p align="center">
  <img src="src-tauri/icons/research-workbench.svg" width="76" height="76" alt="">
</p>

<h1 align="center">Research Workbench</h1>

<p align="center">
  <strong>读论文，对照代码，回到原文查证。</strong><br>
  把论文、代码和笔记放在同一个本地项目里，点开回答中的引用，查看 PDF 原页或代码行。
</p>

<p align="center">
  <a href="README.en.md">English</a> · <a href="#下载与安装">下载与安装</a> · <a href="#第一次使用">第一次使用</a> · <a href="docs/PROJECTS.md">项目指南</a>
</p>

<p align="center">Windows x64 · 0.6.0 源码已公开，安装包尚未发布</p>

## 从一个研究问题开始

> 论文说训练集和测试集按患者划分。代码里用的是患者编号，还是每次检查的编号？

**虚构示例**　假设论文写明「同一患者只出现在一个集合」，脚本却用 `visit_id` 分组。点开两处引用后，还要查一件事：同一患者的多次检查是否跨了集合？

- **调研一个新方向**　在「文献发现」选择调研角色，发起调研，查看候选论文和分析结果。
- **精读一篇论文**　在 PDF 中选中一段原文，加入笔记或发给 Agent 追问。
- **比较多篇论文**　在文献库勾选论文，打开「科研分析 → 证据矩阵」，自定义研究对象、划分方法等字段，核对提取结果和摘录。
- **对照论文与代码**　关联论文、导入本地代码文件夹，选定资料后一起提问。

## 下载与安装

**Windows x64** · 0.6.0 目前仅提供源码。可在 [GitHub Releases](https://github.com/Leestars21/research-workbench/releases) 查看后续发行版。Windows 安装包格式为 NSIS（`.exe`），源码 ZIP 不能直接安装。

### 从源码启动

请先准备 WebView2 Runtime、Node.js 20.19+（20.x）或 22.12 及以上版本、npm、Rust stable（MSVC x64）、Visual Studio C++ Build Tools 和 Windows SDK。

从本页 **Code → Download ZIP** 下载并解压源码，或克隆仓库。在包含 `package.json` 的根目录打开 PowerShell，依次运行以下命令。首次运行通常需要联网下载 npm 和 Cargo 依赖。

```powershell
npm ci
npm run tauri -- dev
```

这是桌面开发模式。单独运行 `npm run dev` 只启动前端服务。

## 第一次使用

**先读一篇论文。** 按 **Ctrl+O** 打开本地 PDF，选中一句话，点击「加入笔记」。这一步无需 Zotero 或模型密钥。

**已有 Zotero 文献库？** 保持 Zotero 桌面端运行并启用本地 API。在「设置 → 文献与阅读 → Zotero 与文献库」核对地址（通常为 `http://127.0.0.1:23119`），保存并刷新分类。点击论文标题后，选择要读的附件。

### 选择问答服务

可以使用已连接的 Agent，也可以添加自己的 OpenAI 兼容服务。

1. 打开「设置 → Agent 与模型 → API 服务 → 连接」，点击「添加自定义服务」。
2. 填写服务地址（Base URL）、模型名称和服务所需的密钥，保存后在「模型测试」验证工具调用能力。
3. 新建本地讨论，点击 Agent 输入区的模型按钮，在「问答后端」选择供应商和模型。发送前核对资料范围与费用。

### 把论文和代码放在一起读

1. **关联论文。** 在文献库勾选论文，进入「科研项目与笔记 → 新建项目」，填写研究问题，核对关联数量并保存。
2. **导入代码。** 在项目的「资料」页点击「选择文件夹 → 查看导入预览」，检查文件清单和警告，确认导入资料副本。原文件修改后需重新导入。「项目 Agent 工作目录」只用于新任务，设置它不会导入文件。
3. **带着问题查证。** 在「讨论」页输入问题，选择本次任务资料，点击「检索并查看资料」，再选「与 Agent 讨论已查看资料」。打开回答中的引用，对照论文页和代码行。若来源缺失或已换版，先核对版本再引用结论。

## 常见问题

**资料会离开电脑吗？** 工作区在本机保存数据库、笔记和导入的副本。在线调研会访问外部来源，使用远程模型时，问题和相关资料可能发送给相应服务并产生费用。处理未公开数据前，请检查文件清单、授权范围和服务条款。参见[数据保存与迁移](docs/DATA_STORAGE.md)。

**证据矩阵提示「来源不足」怎么办？** 检查全文是否可检索，再回到原文核对。「来源不足」不能证明论文没有报告该项。

## 开发与贡献

反馈问题时请附版本、复现步骤和脱敏示例，移除密钥和私人资料。[使用帮助](docs/HELP_051.md) 标注为 0.5.4，部分界面可能与 0.6.0 有差异。

<details>
<summary>在 Windows x64 上打包安装程序</summary>

准备好 npm 依赖、NSIS 工具及插件后，在仓库根目录按顺序执行。每步成功后再继续。已有同名 CLI 文件时复制会停止，请先核对版本。

```powershell
$ErrorActionPreference = 'Stop'
$triple = 'x86_64-pc-windows-msvc'
cargo build --locked --release -p research-cli --bin research-workbench-cli --target $triple --target-dir target
if ($LASTEXITCODE -ne 0) { throw 'CLI build failed' }
New-Item -ItemType Directory -Force release-inputs | Out-Null
[IO.File]::Copy("$PWD\target\$triple\release\research-workbench-cli.exe", "$PWD\release-inputs\research-workbench-cli-$triple.exe", $false)
npm run bundle
```

打包命令会自动构建前端。公开快照缺少部分测试和示例文件，请使用默认功能集。安装包不附带 WebView2 Runtime。

</details>

## 许可

本项目采用[源码可用许可 MITNA-1.0](LICENSE)，含适用对象限制，未经 OSI 批准。使用、修改或再分发前请阅读完整条款及[第三方声明](docs/THIRD_PARTY_NOTICES.md)。
