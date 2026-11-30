# PHP 中文文档 · OpenIDEA 原生适配

为 **OpenIDEA 0.1.55** 准备的离线 PHP 内置函数中文悬浮文档插件。原版 JetBrains Chinese PHP Document 的 `.jar` 依赖 IntelliJ / PHP 插件接口，不能直接在 OpenIDEA 中安装；本项目使用 OpenIDEA 原生 WebAssembly 插件接口重新实现文档展示。

**当前状态：源码及手动云端工作流已准备，尚未执行云端 Rust 测试、编译和官方安装包检查，也尚未在真实 IDE 中验证 Hover。仓库中没有可安装的 `.wasm` 或 `.oiplugin`，不将“源码已写好”称为“插件已经可用”。**

## 功能范围

- 在 PHP 内置函数调用名称上悬浮，追加离线中文文档，保留语言服务原有内容。
- 随 WASM 编译嵌入静态有序文档表，运行时不联网、不调用在线翻译，也不在首次 Hover 解析大型 JSON。
- 保留中文说明和代码示例，附 PHP 官方中文手册入口；移除不安全 HTML、远端图片和非官方链接。
- 不读取任意项目文件、不修改编辑器内容、不执行外部程序。
- 首版只收录有中文说明的顶层函数；不收录类方法。对超长文档显示官方手册入口。

## 无须在本机安装编译工具

所有 Rust 测试、WASM 编译及打包均由 GitHub Actions 完成。使用者电脑**不需要 Rust、Cargo、WASM target 或 openidea-plugin CLI**。最终只需下载并安装 `.oiplugin`。

### 1. 准备 GitHub 仓库

1. 选择你有权使用的 GitHub 仓库；如不希望源码及构建日志公开，使用私有仓库，并查看 GitHub Actions 的额度和计费设置。
2. 上传本项目源码，**保留目录结构，尤其是 `.github/workflows/build.yml`**。不要只上传一个源码 ZIP 到仓库，否则 Actions 不会识别其中的工作流。
3. 不上传 `node_modules`、`target`、本地凭据、IDE 配置或下载缓存。`.gitignore` 已列出生成目录。
4. 本项目不会自行创建仓库、上传源码或触发远端构建。

### 2. 核对文档数据许可

阅读 [NOTICE.md](NOTICE.md)。PHP 手册内容采用 CC BY 3.0+，历史 phpstorm-stubs 采用 Apache-2.0。原插件 Marketplace 声明 MIT，但其源码仓库缺少 LICENSE，许可范围仍应在分发前向上游补证。

**确认有权使用并将历史数据上传到所选仓库及 Actions 后**，才运行工作流并勾选 `license_reviewed`。有疑问时停止，不要把勾选视作获得上游授权。云端安装包将带来源、处理方式及许可声明。

### 3. 手动运行云端构建

1. 打开仓库 **Actions**。
2. 选择 **“构建 OpenIDEA PHP 中文文档插件”**。
3. 点击 **Run workflow**，核对分支及许可确认项后运行。
4. 工作流依次运行 Node 测试、固定版本数据下载与 Git blob 校验、索引构建、Rust 单元测试、WASM 编译、官方 CLI 校验及打包。
5. 只有全部步骤成功，才会在运行页面底部生成 `chinese-php-document-openidea-0.1.0` artifact。工作流不会创建公开 Release，也不会自动安装插件。

如失败，请查看对应失败步骤，不要把红色运行中的中间文件当作有效安装包。

### 4. 下载并安装

1. 下载 Actions artifact（通常是 ZIP），先解压。
2. 找到 `local.chinese-php-document-0.1.0.oiplugin`，**不是外层 artifact ZIP**。
3. 在 OpenIDEA 的插件设置中选择 **Install Plugin from Disk / 从磁盘安装插件**，选择 `.oiplugin`。
4. 这是未签名的个人适配包，不是官方市场发布；如 IDE 提示来源确认，核对仓库、构建运行及 `SHA256SUMS` 后再决定是否信任。
5. 按 IDE 提示启用或重启。它不覆盖其他插件。
6. 下载的 `.oiplugin` 内含架构无关的 WebAssembly，Linux 云端编译产物可供 Windows 上的匹配 OpenIDEA 使用；实际兼容仍以该版本官方检查及 IDE 验证为准。

### 5. 实际验证

在 OpenIDEA 中打开 `examples/demo.php`，确认文件被识别为 PHP：

- 停在 `strlen`、`strpos`、`array_map`、`json_encode`、`mb_strlen` 和 `join` 名称上，检查中文说明与覆盖范围。
- 原有 PHP 语言服务内容应保留，中文内容随后追加。
- 字符串、注释、对象方法、静态方法、显式命名空间函数以及未知函数不应错误显示全局函数文档。
- 关闭网络后再次查询已打包的函数，文档应仍可读取。
- emoji 后面的函数名范围应正确。

Ctrl+Q 是否调用同一文档入口需要在真实 OpenIDEA 中确认；本项目不抢占该快捷键，也不宣称与 PhpStorm 的 Quick Documentation 完全等价。若没有内容，先核对插件已启用、当前文件语言、函数是否在数据覆盖范围内及插件日志。

## 已知限制

- 文档源固定为 2022 年的上游提交，主要对应 PHP 4/5/7，**不是 PHP 8+ 的完整或最新文档**。签名、行为及新增函数请以当前官方 PHP 手册为准。
- 不是整个项目的 PHP 语义解析器。命名空间内的同名用户函数、`use function` 别名等不能完全消歧。
- 仅支持 `<?php` 和 `<?=` PHP 代码段，不处理历史短标签 `<?`；对不确定的调用位置保守不显示。
- 不将字符串插值和 heredoc 内部表达式作为函数调用展示。
- 超过 2 MiB 的编辑器文档不提供本插件的悬浮结果。
- 尚未完成云端和真实 IDE 验证；转换器修改后仍须重跑测试，不承诺第一次云端构建必然通过。

## 固定版本与构建记录

- OpenIDEA 应用：v0.1.55。
- SDK：`ba880dac06a921162ae71c0f402c3655096bb1c2`，对应插件 API **1.18**。`engines.openidea = "^1.18"` 指的是插件 API，不是应用版本号。
- 数据：`fw6669998/php-doc@b1fc4033c7d43a48a6ba6919cc4c8d8a93ab4438`。
- 打包 CLI：官方 v0.1.55 Linux x86_64 发布资产。
- npm 依赖通过 `package-lock.json` 固定，安装禁止 lifecycle scripts。
- 首次云端运行生成 Cargo.lock，并与安装包、数据覆盖率、工具链版本和工具哈希一起保存到 artifact。首次运行后的传递依赖复现，应使用该锁文件；确认后可将其加入源码仓库。
- Rust 使用云端 stable；如需逐位可复现，须进一步固定首次验证通过的 Rust 工具链及 CLI 资产哈希。当前不声称逐位可复现。

## 给维护者的命令

仅数据处理和测试需要现有 Node.js 20；npm 依赖均为纯 JavaScript，并非本机编译工具：

```sh
npm ci --ignore-scripts
npm test
node scripts/fetch-data.mjs
# 上一条命令打印数据目录；将实际目录作为参数传入，不要在下载目录中运行脚本。
node scripts/build-docs.mjs --source /path/to/downloaded/library --out data
```

Rust 命令由云端执行；未生成 `data/functions.rs` 前不能直接执行 cargo test：

```sh
cargo generate-lockfile
cargo test --locked
cargo build --locked --release --target wasm32-wasip2
```

源码许可见 [LICENSE](LICENSE)，第三方文档及 SDK 许可见 [NOTICE.md](NOTICE.md)。
