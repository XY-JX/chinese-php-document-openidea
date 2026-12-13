# PHP 中文助手 · OpenIDEA 插件

PHP 开发中文助手：内置函数中文文档、补全与签名帮助、注解支持、弃用函数提示、行内参数名提示、项目源码卡片。原版 JetBrains Chinese PHP Document 的 `.jar` 依赖 IntelliJ / PHP 插件接口，不能直接在 OpenIDEA 中安装；本项目使用 OpenIDEA 原生 WebAssembly 插件接口重新实现文档展示。

**当前状态：文档来源已换基为 PHP 手册官方中文译本（php/doc-zh），本地全量构建通过：1,554 个函数页归并为 1,552 个函数（跳过 2 个方法页），33 处共享引用已解析；npm 23 项与 Rust 53 项测试全绿。建议在真实 OpenIDEA 中安装后按 §4 验证 Hover 效果。**

## 功能范围

- **内置函数补全与签名帮助**：str_ 补全出带中文说明的 strpos(haystack, needle)；调用时给中文参数提示。
- **弃用函数诊断**：each()/mysql_query() 等给出中文弃用警告与替代建议。
- **行内参数名提示**：调用处显示 →haystack: 形式的参数名（可在设置关闭）。
- **PHPDoc 模板片段**：phpdoc/phpdocm/cls 等片段快速生成中文占位注释。

- 在 PHP 内置函数调用名称上悬浮，追加离线中文文档，保留语言服务原有内容。
- **速览布局**：悬浮统一为「签名置顶 → 分隔线 → 一句话标题 → 参数速览 → 详情章节 → 来源」——一眼可见签名与参数。内置函数正文沿用官方中文章节（说明 / 参数 / 返回值 / 示例 / 注释 / 参见）；框架/自定义符号的源码悬浮同布局，完整保留方法注释：docblock 摘要、参数速览、参数说明（含描述）、返回值、`@see` 等标注、来源路径。
- **开关：隐藏系统悬浮（默认关闭）**。在 设置 › 插件 › PHP 中文文档 中打开「隐藏系统悬浮，只显示中文文档」（设置支持**项目级覆盖**：选择「此项目」可按项目单独开关）后，插件会把 `hover` 从 PHP 语言服务器的功能列表中移除（写入项目 `.openidea/settings.toml`，带标记、可回滚；需要授予 **project.write** 权限），并**弹窗引导重新打开项目**（确认即自动重开，等效重启生效）。关闭开关会原样恢复并同样弹窗确认。
- **未翻译兜底**：开关打开时，内置函数未收录中文翻译的，显示 **php/doc-en 官方英文原文**（标注「未收录中文翻译」，手册链接指向英文站；仅当原文也缺失时才退回手册链接兜底）；**框架、类与自定义函数**则从项目符号索引查找定义，显示「来自项目源码」的签名与 docblock 注释（同类名多候选时最多列 3 个，查询结果有缓存）。悬浮会按调用点接收者（`$x->`、`Foo::`、`$this->`）解析类名做**消歧**——能确定类型时只展示真正被调用的实现；「来源」为可点击的文件链接。开关关闭时这些都由语言服务器的英文悬浮接管。
- **其他语言的源码卡片**：Python / JavaScript / TypeScript / Go / Rust / Java / C# 等语言的自定义函数与方法，开关打开时同样弹卡片——定义行按语言识别（`def` / `function` / `func` / `fn` 等），docstring、JSDoc、`//`、`///` 注释**原样输出、不翻译**，代码围栏按语言高亮。内置函数文档仅覆盖 PHP；其他语言的系统悬浮保留（避免内置符号失去提示）。
- **常量与属性**：内置常量（`SORT_ASC`、`PHP_EOL` 等，中英双表 6,000+ 条）随时弹卡片；项目里定义的**常量与变量**同样支持——`const X`、`define('X', …)`、类属性、函数参数（`Request $user` / `x: Type`）、赋值（`$result = …` / `MAX = 10`）与其他语言的 `const`/`let`/`var` 声明，开关打开时显示源码卡片（含注释）。悬停变量本身时优先展示其**类型的定义卡片**，解析不出类型则回退声明行卡片（头部带类型标注）；`$this` / `self` 显示所在类卡片；`$_SERVER` 等超全局变量显示类型简卡。
- **原生能力保留**：开关只从语言服务器的 `features` 移除 `hover` 一项——**补全、跳转定义、查找引用、诊断与快速修复、签名提示、重命名、格式化等 OpenIDEA 原生能力全部保留**；悬浮卡片内的手册与 `file://` 来源链接可点击跳转。关闭开关即完全恢复语言服务器的原生悬浮。
- 悬浮内容的拼接顺序由 OpenIDEA 宿主决定：语言服务器（如 Intelephense）的悬浮在上，插件内容以分隔线追加在下，插件 API 无法调换两者顺序；上述开关是从语言服务器一侧移除 hover 能力来实现「只显示中文」的。
- 随 WASM 编译嵌入静态有序文档表，运行时不联网、不调用在线翻译，也不在首次 Hover 解析大型 JSON。
- 不修改编辑器内容、不执行外部程序、不访问网络。源码卡片仅在开关打开时读取项目中的符号定义与注释（见下文「能力声明」）。
- 只收录官方译本中含中文内容的顶层函数页，中文未覆盖的内置函数收录官方英文原文；不收录类方法；跳过更新日志、错误章节等非悬浮必需内容。对超长文档显示官方手册入口。

## 文档来源与许可

- 内容：**PHP 手册官方中文译本**（`php/doc-zh`，固定提交 + 归档 SHA-256 校验），署名 PHP Documentation Group 与中文翻译小组，CC BY 3.0+。
- 实体回退：`php/doc-en` 的 entities 文件（逐文件哈希校验），仅补中性实体；中文定义一律优先。
- 许可与译者署名见 [NOTICE.md](NOTICE.md)；每条悬浮均附官方中文手册入口。

## 能力声明

安装时只会请求下列能力；插件不声明 `net:`、`process:`、`fs.`、`ide.commands` 等其他高风险能力。

| 能力 | 风险 | 为什么需要 |
|---|---|---|
| `project.read`（必需，低） | 低 | 读取项目内符号定义与注释，生成框架/自定义符号的源码悬浮卡片；只读取符号命中的源文件，不遍历无关文件。 |
| `events`（必需，低） | 低 | 订阅 `settings-changed`，在用户切换「隐藏系统悬浮」后同步项目设置并提示重开项目。 |
| `project.write`（可选，高） | 高 | **仅**用于把开关写入项目 `.openidea/settings.toml`（移除/恢复语言服务器的 `hover` 功能项，带标记、可回滚）。拒绝或撤销后开关降级为提示，其余功能不受影响。 |

## 无须在本机安装编译工具

所有 Rust 测试、WASM 编译及打包均由 GitHub Actions 完成。使用者电脑**不需要 Rust、Cargo、WASM target 或 openidea-plugin CLI**。最终只需下载并安装 `.oiplugin`。

### 1. 准备 GitHub 仓库

1. 选择你有权使用的 GitHub 仓库；如不希望源码及构建日志公开，使用私有仓库，并查看 GitHub Actions 的额度和计费设置。
2. 上传本项目源码，**保留目录结构，尤其是 `.github/workflows/build.yml`**。不要只上传一个源码 ZIP 到仓库，否则 Actions 不会识别其中的工作流。
3. 不上传 `node_modules`、`target`、本地凭据、IDE 配置或下载缓存。`.gitignore` 已列出生成目录。

### 2. 发布版本

1. 同步 `plugin.toml`、`Cargo.toml` 的 `[package]`、`package.json` 及 `Cargo.lock` 根包的 version（**四处必须一致**，只接受无前导零的 `MAJOR.MINOR.PATCH`；版本变更后执行 `cargo generate-lockfile`）。CI 第一步 `release-version.mjs` 会拦截不一致。
2. 在包含版本修改的提交上打 tag 并推送（例如 `git tag v0.2.0 && git push origin v0.2.0`）。普通分支 push 不触发构建；`v*` tag push 或手动运行工作流才会构建。
3. 工作流依次校验版本、运行 Node 测试、下载并校验官方译本数据、生成文档表、运行 Rust 测试、构建 WASM、执行官方 check → pack → check，再生成 SHA256SUMS。
4. 只有构建全部成功，独立发布任务才会创建该 tag 对应的公开 **GitHub Release**（附 `.oiplugin`、`SHA256SUMS`、`coverage.json`、`Cargo.lock` 等）。同名 Release 已存在时明确失败，不覆盖旧版本。

#### 保留手动构建

打开仓库 **Actions** → 选择 **“构建并发布 OpenIDEA PHP 中文文档插件”** → **Run workflow**。成功后可下载 artifact（保留 14 天）；手动构建不创建 Release。

### 3. 下载并安装

1. 从 Release（或手动构建 artifact）中选择 `xy-jx.chinese-php-document-<version>.oiplugin`，**不是外层 artifact ZIP**。
2. 在 OpenIDEA 的插件设置中选择 **Install Plugin from Disk / 从磁盘安装插件**，按提示启用或重启。
3. CI 签名构建的包可通过发布者公钥验证；本地手动打包可为未签名。如 IDE 提示来源确认，核对仓库、构建运行及 `SHA256SUMS` 后再决定是否信任。
4. `.oiplugin` 内含架构无关的 WebAssembly，Linux 云端编译产物可供 Windows 上的匹配 OpenIDEA 使用；实际兼容以该版本官方检查及 IDE 验证为准。

### 4. 实际验证

在 OpenIDEA 中打开 `examples/demo.php`，确认文件被识别为 PHP：

- 停在 `strlen`、`strpos`、`array_map`、`json_encode`、`mb_strlen` 和 `join` 名称上，检查中文说明与覆盖范围；插件区块内中文标题应在签名之前，章节标题为「说明 / 参数 / 返回值 / 示例 / 注释 / 参见」。
- 原有 PHP 语言服务内容应保留，中文内容随后追加。
- 字符串、注释、对象方法、静态方法、显式命名空间函数以及未知函数不应错误显示全局函数文档。
- 关闭网络后再次查询已打包的函数，文档应仍可读取。

若没有内容，先核对插件已启用、当前文件语言、函数是否在数据覆盖范围内及插件日志。

## 已知限制

- 译本覆盖落后于英文原版的部分函数可能未收录；已收录页面的签名以译本为准，新版本 PHP 行为请以官方手册为准。
- 不是整个项目的 PHP 语义解析器。命名空间内的同名用户函数、`use function` 别名等不能完全消歧。
- 仅支持 `<?php` 和 `<?=` PHP 代码段，不处理历史短标签 `<?`；对不确定的调用位置保守不显示。
- 不将字符串插值和 heredoc 内部表达式作为函数调用展示。
- 超过 2 MiB 的编辑器文档不提供本插件的悬浮结果。
- 尚未完成真实 IDE 验证；转换器修改后仍须重跑测试。

## 固定版本与构建记录

- OpenIDEA 应用：v0.1.55；SDK：`ba880dac06a921162ae71c0f402c3655096bb1c2`，插件 API **1.18**。
- 文档数据：`php/doc-zh@68527e1ddb0ac62a31cde2bd10c0095a3c10bc3c`（归档 SHA-256 见 `scripts/fetch-manual.mjs`）；实体回退：`php/doc-en@c3020fde9f8101f72fec121f96873d7eb3e0f6a2`。
- npm 依赖通过 `package-lock.json` 固定，安装禁止 lifecycle scripts；Rust 使用云端 stable。

## 给维护者的命令

数据处理和测试支持 Node.js 20+；云端使用 Node.js 24。**开发规范、插件 API 事实清单与踩坑录见 [DEVELOPMENT.md](DEVELOPMENT.md)（AI 协作必读）。**

```sh
npm ci --ignore-scripts
npm test
node scripts/fetch-manual.mjs
# 上一条命令打印数据目录与实体目录，作为参数传入：
node scripts/build-docs.mjs --source /path/to/doc-zh --en-entities /path/to/en-entities --out data
```

未生成 `data/functions.rs` 前不能直接执行 cargo test：

```sh
cargo generate-lockfile
cargo test --locked
cargo build --locked --release --target wasm32-wasip2
```

源码许可见 [LICENSE](LICENSE)，第三方文档及 SDK 许可见 [NOTICE.md](NOTICE.md)。
