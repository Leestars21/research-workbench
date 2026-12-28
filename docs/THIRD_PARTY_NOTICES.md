# 第三方许可说明：独立生产发行输入候选

中文 · [English](THIRD_PARTY_NOTICES.en.md)

本候选以 I23 的 476 项 I22 源文件与 92 项已验证 dist 为基线；本轮替换源 PNG/ICO 与既有 dist 品牌 PNG，并增加批准原创 SVG，变更及字节绑定见当前候选 manifest。195 项准入资源包含 190 份许可文本、三个索引、本文与 bundle 配置；新增英文说明后，运行时映射包含文本、索引及中英文说明，共 195 项；本次另纳入根 LICENSE，当前共 196 项。构建配置留在源码树。本候选的自有代码、文档与提示词已获权利方批准按 MITNA-1.0 授权，版权署名为 2026 Leestars21，发布者为 researchworkbench；publicAdmission=false，公开及发行仍待批准。

## 依赖证据

[Node 索引](../configs/node-dependency-licenses.json) 的 313 项路径与版本按当前 package-lock.json 核对。[Rust 索引](../configs/rust-dependency-licenses.json) 的 309 项观察身份与 Cargo.lock 中 552 项 registry 锁记录核对。Cargo.lock SHA-256 为 4290398d328ecf2fc61262fdf89a79a17f2e9b54bde519d4d2a1718808b9b5e7。索引中的旧编译日志、EXE、源向量及工具观察属于历史证据；当前候选没有新 release 构建。新构建出现额外依赖时，必须追加来源与许可核验，不能把该观察并集当作所有平台的完整发行依赖。

190 份 [许可文本](licenses/) 保留准入原始字节，五项排除的旧版本文本未选入。许可索引的上游源路径属于来源元数据，未复制 deps、target、工具链或缓存。

## 原生资源与安装

[WebView2 SDK 元数据](../configs/webview2-sdk-license.json) 对应 [SDK 许可](licenses/Microsoft-WebView2-SDK-1.0.3800.47-LICENSE.txt)。SDK 封装及静态 loader 的历史证据不代表目标机器具有 Runtime。独立 NSIS 配置使用 skip，离线安装目标必须预先具备兼容 Runtime，安装行为尚未验证。

[NSIS 3.13 COPYING](licenses/NSIS-3.13-COPYING.txt) 保留准入字节，工具版本、可执行文件及插件仍需在实际打包前绑定。图标采用 Lee 已批准的原创粉白星光书签方案。原始 `src-tauri/icons/research-workbench.svg` 为 859 字节，SHA-256 为 `A39055C34ABF0E7CA343870F1DFA23759C4D3FB8F1DEBAFCEED5E1876EB6ED53`，按原始字节保存。16、24、32、48、64、128、256 px 透明 PNG 及保留全部七种尺寸的 ICO 由本机 QtSvg 离线渲染；不声明与 Cloud 渲染包字节一致。源品牌 PNG/ICO 与既有 dist 品牌 PNG 已同步替换，dist 保留原引用路径且未重新构建。原创图标沿用已确认的项目公开署名 `2026 Leestars21`。

## 当前发行状态

CLI sidecar、GUI release EXE 和 NSIS 安装器尚未生成并绑定到本候选。已有旧 release EXE 不作当前发行物。后续以唯一候选 manifest、锁、生产协议 feature、实际命令、退出码、前后输入哈希及最终产物 SHA-256 建立绑定。本文按原目录结构映射到安装资源，保留相对链接。自有内容的许可与公开署名已确认；原创图标已按批准方案在本候选本地接入，最终发布仍需单独批准。

## 项目许可与署名

自有代码、文档与提示词的版权署名为 **Copyright (c) 2026 Leestars21**，发布者保留为 **researchworkbench**。这些自有内容采用根目录 [LICENSE](../LICENSE) 中的 **MIT + NO ANTHROPIC License (MITNA-1.0)**，标识为 `LicenseRef-MITNA-1.0`。该许可属于源码可见（source-available），含实体与处理工具限制，不符合 OSI 的 Open Source Definition；不能简称为普通 MIT 或 MIT-0。

根 LICENSE 采用 Learnmore-smart/mitna 的固定提交 `8aa90e8bf7b7dfa25a3311cc9b0eb29ea1aeee5c` 完整文本，仅将模板版权名替换为已确认的 `2026 Leestars21`。其条款适用于权利方有权许可的自有内容。第三方代码、数据、SDK、许可文本及 notices 继续遵守各自上游许可，保留原版权、授权与接收者权利；MITNA 的排除与 flow-down 不附加到这些独立第三方部分。原创图标沿用已确认的项目公开署名，其原始 SVG 与本地派生资源的绑定见上文及当前候选 manifest；实际发行资源绑定仍需随具体产物核验。

JSZip 3.10.2 采用上游明确允许的 MIT 分支，保留 [完整双许可原文](licenses/npm-jszip-3.10.2-LICENSE.markdown.txt)。pako 1.0.11 的 `MIT AND Zlib` 及其他 AND 条目要求同时保留适用义务；旧式 slash 字段不自动认定为 OR。CC-BY-4.0 数据若进入发行物，仍需保留适用署名、许可链接和修改标识；本次未重新验证其发行归属。

既有 Anthropic Messages 协议支持保持现状。该接口能力不授予将本项目受 MITNA 约束的源码、文档、提示词、schema 或派生材料交由第 2 节排除实体或工具处理的权利；具体请求内容和路由须按第 2 节判断。

## MPL-2.0 对应源码获取与义务

下列版本来自当前 Rust 许可索引，归档校验值与 Cargo.lock 对应条目一致。对应上游 Source Code Form 可按 crates.io 的标准归档地址取得，并核对 Cargo.lock 中的 SHA-256 checksum。下列地址本次未联网验证或下载；不能据此声称已提供某个未生成发行物的完整对应源码。

| Covered Software | 对应版本 | 上游源码归档获取地址 |
| --- | --- | --- |
| cssparser-macros | 0.7.1 | [cssparser-macros-0.7.1.crate](https://static.crates.io/crates/cssparser-macros/cssparser-macros-0.7.1.crate) |
| cssparser | 0.37.0 | [cssparser-0.37.0.crate](https://static.crates.io/crates/cssparser/cssparser-0.37.0.crate) |
| dtoa-short | 0.3.5 | [dtoa-short-0.3.5.crate](https://static.crates.io/crates/dtoa-short/dtoa-short-0.3.5.crate) |
| option-ext | 0.2.0 | [option-ext-0.2.0.crate](https://static.crates.io/crates/option-ext/option-ext-0.2.0.crate) |
| selectors | 0.38.0 | [selectors-0.38.0.crate](https://static.crates.io/crates/selectors/selectors-0.38.0.crate) |

完整 MPL-2.0 文本保留于 [Rust 许可索引的 licenseFiles](../configs/rust-dependency-licenses.json)，并见 [selectors 的许可原文](licenses/rust-selectors-0.38.0-LICENSE.txt)。这些 covered source 及其修改继续按 MPL-2.0 授权，接收者的源代码权利不受顶层 MITNA 限制。MPL 第 3.1–3.4 节要求保留源许可与 notices；分发可执行形式时，必须及时告知合理获取实际对应 Source Code Form 的方式，收费不得超过向接收者分发的成本。若上游 covered source 经修改，必须提供该版本的实际修改源码，单列未修改的上游归档链接不足以履行义务。

本候选已完成许可、署名与原创品牌资源的本地整改，没有生成可执行发行物。根 LICENSE 在 src-tauri/bundle.conf.json 中配置映射到资源 LICENSE；两份 NOTICE 的 ../LICENSE 相对链接按该资源布局可解析。实际安装资源及法律文案仍须随具体发行物验证。实际发行依赖闭包、covered-source 修改状态、归档可获取性和最终发行绑定仍须随具体产物核验。
