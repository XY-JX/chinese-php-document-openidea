# OpenIDEA 插件生态与实现方案参考文献

> **用途**：后期优化的选型与借鉴依据。内容来自 2026-12-25 对登记仓库 `l0ng-ai/openidea-plugins`、OpenIDEA 官方插件文档及 10+ 标杆插件源码的实证研究。
> **时效说明**：生态数据与 API 版本会演进，引用前请核对最新（官方文档以 `l0ng-ai/openidea` 仓库 `plugins/README.md` 为准，本地快照曾存于 `D:\phpEnv\www\work\oi-plugins-readme.md`）。
> **配套阅读**：本项目架构见 [DEVELOPMENT.md](DEVELOPMENT.md)；官方 API 文档第 2 章的硬约束与本文第 3 节互补。

---

## 1. 登记仓库与生态画像

### 1.1 登记机制（对我们发版/登记的约束）

`l0ng-ai/openidea-plugins`（Apache-2.0，68 star / 266 fork / 1009 提交）是 OpenIDEA 官方插件登记处。机制要点：

- **发布者**：持有插件 id 前缀（我们是 `xy-jx`），`publishers/<id>.toml` 记录 Ed25519 公钥与可改条目的 GitHub 账号。
- **登记条目**：`plugins/<publisher>.<name>.toml` 的每个 `[[versions]]` 固定一个发行包（URL + SHA-256），保留历史版本——**每个版本记录它所需的插件 API（`engines.openidea` 逐版本收窄），OpenIDEA 为旧 IDE 用户安装它能加载的最新版**。index 只保留每个 API 要求的最新版，不需要的旧表可删。
- **CI 校验链**：每次变更下载每个包 → 校验 SHA-256 → `openidea-plugin check`（对照最新 OpenIDEA 发行版跑安装同款检查）→ 按发布者公钥验签 → 发布 `index.json` + `catalog.json` 到 `index` release → **一小时内合入 IDE 插件市场**（Settings › Plugins › Available）。
- **日常守护**：定时任务每日对最新 OpenIDEA 复检所有插件；失败会开 issue 通知，**30 天内未出修复版即下架**。
- **审核规则**：新发布者/新插件由维护者审源码与能力申请理由；版本更新由 owner 提交、检查通过后维护者合并。要求：公开开源仓库、README 说明用途及每项 `network:`/`process:` 等高风险能力的理由、无混淆代码。
- **密钥与撤销**：新增密钥需旧密钥背书（`openidea-plugin endorse`）写 `[endorsements]`；丢失的密钥不可背书，只能请撤销（`revoked.toml` / `revoked-keys`），用户下次更新需确认新签名。
- **可选字段**（市场曝光）：`[[screenshots]]`（API 1.26 起最多 5 张，随包发布）、`suggest = [...]`（项目含这些文件时出现在「为此项目推荐」，最多 8 条相对路径、无 glob）。**我们已用 `suggest = ["composer.json"]`。**

### 1.2 生态规模（2026-12-25 快照）

- 621 个插件版本条目、254 位发布者、16 个 open issue。
- 分类分布：`tools` 382、`frameworks` 187、`languages` 78、`vcs` 67、`linters` 44、`ai` 43、`themes` 41、`icon-themes` 9、`other` 5。
- 头部下载量：`aritti.ignore` 21847、`aritti.spring-boot` 18920、`aritti.dotenv` 17258、`aritti.spring-beans` 13942、`allon2.mybatis-helper` 13351、`aritti.spring-web` 12981。
- 我们的 `xy-jx.chinese-php-document`（0.5.25 时点）：1425 下载、`engines ^1.18`、能力 `project.read / events / project.write / storage`。**在 languages 类中下载量居前**。
- 「Featured」（维护者精选）：README 说由 `featured.toml` 驱动，但 main 分支尚无此文件，index 内 `featured` 全为 false——**精选机制存在但尚未启用**，后期可留意是否上线（上线后争取入选是免费的曝光位）。

---

## 2. 优先学习的插件（回查清单）

按下载量与技术代表性选出，仓库地址可直接回看源码。**「看什么」是我们二次挖掘时的入口。**

| 插件 | 仓库 | 下载 | 类别 | 优先学什么 |
|---|---|---|---|---|
| aritti 系列（29 个） | `arnaud-ritti/openidea-plugins` | 2.2万～1.3万 | 多类别 | monorepo 工程化、发版流水线、能力最小声明 |
| allon2.mybatis-helper | `allon2/mybatis-helper` | 1.3万 | frameworks | 冷热双路径索引、缓存语义、fuel/预算踩坑 |
| ruyimg 系列 | `RuyimgByCN/openidea-{toolset,mybatis-pro,translation}` | 数千级 | tools/frameworks | 大项目索引、预算守卫、WebView 面板、MCP/skills |
| woshijxh.go-chinese-document | `woshijxh/go-chinese-document` | 同类第一 | languages | 中文文档数据组织、构建期静态表、悬停卡片 |
| yzPeedro/laravel-openidea | `yzPeedro/laravel-openidea` | PHP 最成熟 v0.17.1 | frameworks | 自研词法扫描、时间片索引、精准失效 |
| xshiyun.php-annotations | `xshiyun/PHP-Annotations-for-OpenIDEA` | — | languages | PHP 注解解析、plan_import 补 use 避重名 |
| NukeBoy.openidea-composer | `NukeBoy/openidea-composer` | — | tools | 依赖安全检查、plugin_dir 落盘缓存、网络韧性 |
| konakona.laravel-facades | `54853315/openidea-laravel-facades` | — | frameworks | `_ide_helper.php` 桩文件消全局别名报错 |
| absolutelyzero.stock-ticker | `absolutelyZero/openidea-plugin-stock-ticker` | — | tools | 侧边栏面板、定时刷新、宿主 WebView 行为边界 |
| haiyoucuv.universal-viewer | `haiyoucuv/openidea-universal-viewer` | — | tools | 大文件查看、binary 自定义编辑器、分片读取 |
| mitsuk.markdown-live-preview | `mitsuk-maksim/openidea-markdown-live-preview` | — | tools | 编辑器增量同步、stale 处理 |
| dengliu.kubernetes / jiusi.everytools / sorputi.openidea-collab | 对应同名仓库 | 千级 | tools | 视图/多面板、协作类扩展（备查） |

### 2.1 与我们的直接生态位关系

- `woshijxh.go-chinese-document` 是**唯一同类**（Go 中文文档）：只有悬停 + 搜索、**无补全**；我们悬停/补全/签名帮助/注解/跳转/诊断全链路是**差异优势**，要守住。
- `xshiyun.php-annotations` 与我们的注解支持重叠，可对照其 `plan_import` 与注解参数跳转。
- `pedro.laravel-openidea`、`konakona.laravel-facades`、`vladislav.composer-helper` 是 PHP 生态邻居，可观察其能力申请与登记写法。

---

## 3. 官方 API 底座——硬约束与关键能力

来源：OpenIDEA 主仓库 `plugins/README.md`（《Writing OpenIDEA plugins》，43 万字节）与 `plugins/indexing.md`。以下均为官方文档明说的行为，**不是推测**。

### 3.1 沙箱与预算（性能设计的宪法）

每个插件独占一个 wasmtime Store（无预开目录/环境/网络/继承 stdio）。每次调用受限：

| 资源 | 限额 | 备注 |
|---|---|---|
| **CPU（fuel）** | ≈ **5·10⁹ wasm 指令/调用** | 开 `tasks` 进度句柄后按后台墙钟预算**等比放大**，且每次 `task.report` **续期** |
| **时间** | 命令/激活/停用 5 s；**编辑器 provider 50 ms**（syntax/completion/code-actions/navigation/line-markers），晚到结果被丢弃但实例继续跑，500 ms 强制中断；用户主动导航 500 ms / 2 s | inline-completion 免 50 ms（可联网）但一输入即取消 |
| **内存** | 256 MiB（全部线性内存合计） | 超限 trap |
| **表元素** | 1,048,576（全部表合计） | 超限 trap |

- 每个活跃插件独立线程，调用排队、**实例内绝不并发**。panic/trap/越限会丢弃实例并提示一次，崩溃重启退避 1s/2s/…，**连崩 3 次标 Failed**（可 Reload 恢复）。Settings › Plugins 显示激活次数、调用延迟 p95、崩溃、迟到的编辑器结果、回收次数。
- **推论（对我们）**：悬停/补全/诊断路径上绝不做全量解析与大扫描；重活必须走 `begin_task`（60 s 级 + fuel 续期）或后台索引器。

### 3.2 激活与生命周期

- 懒激活：`on-command` / `on-language:<id>` / `on-file:<glob>` / `on-view:<id>` / `on-schedule:<secs>`（≥60s）/ `on-event:<kind>` / `on-startup-finished`。
- 闲置 5 分钟回收（跑 `deactivate`），回到 Inactive；`on-schedule` 到期激活但不保活。**「activate 时能重建的才放内存」**——持久化放 `storage` 或 `plugin_dir`。
- 贡献声明（命令/菜单/状态栏/主题等）在代码加载**之前**就生效。

### 3.3 能力模型（申请与降级）

- 用户安装时批准；低风险直接列出，高风险按「等价于在本机跑代码」明示；可选能力可在设置里撤销。
- 常用能力：`project.read`（低）、`project.write`（高）、`editor.read`（低）、`editor.write`（中）、`events`（低）、`storage`（低，**64 MiB/插件**，按 UTF-8 字节计键值）、`net:<host>`（中）、`process:<program>`（高）、`lsp:<server>`（高）、`code.semantics`（低，API 1.21：`lsp_definition/hover_info/document_symbols` 等，可信项目）。
- 缺能力返回 `Error::Denied("<cap>")`——**插件继续跑，必须优雅降级**（例：Git Toolbox 无 `vcs.write` 仍显示分支）。
- **`host::fs::plugin_dir()`（API 1.3）**：插件私有目录，读写无需任何 `fs.*`/`project.read` 授权，激活与 provider 调用中（无项目）也可用；文件跨闲置回收/重载/更新/重启存活，卸载才删。**官方推荐用途：「生成的编辑器内容或大于 storage 的缓存」**。→ 我们的索引缓存可放这里，摆脱 64 MiB 限制。

### 3.4 后台文档索引器（DocumentIndexer，API 1.2+）——官方索引模型

`[[contributes.documentIndexers]]`（extensions；API 1.24 起支持 filenames）+ `register_plugin!(Plugin, indexing)`，实现 `openidea_plugin::indexing::DocumentIndexer`。**定位：跨文件关联的后台批处理，不在编辑路径上**。

- `index` 收到文档文本 + 宿主语法支持找到的符号，返回四种产出：`definitions`（键声明处）、`references`（跳转到键定义的区间）、`aliases`（`prefix#` 的键同时在 `target#` 下解析，用于继承成员，链有界）、`markers`（装订线图标，可配 `[[contributes.markerIcons]]` 按 key 前缀换图标/tooltip）。
- **宿主从内存解析点击与装订线，不扫文件、不调插件**；同模块定义优先，多目标出选择器。
- **初始发现复用宿主项目索引**；编辑器以最多 16 文件/批的可取消批次调度；编辑/文件变更先失效受影响条目再重建。
- **Find Usages 与 Rename（API 1.3）直接消费这个图**：定义/引用锚点必须**精确覆盖名字本身**（UTF-16 列），标记排除在外；Rename 合并语言服务器编辑为一个可撤销工作区改动，总显示预览。
- **限额**：单文档 2 MiB；每图 20,000 文件；单文档 4096 定义/引用、4096 标记、256 别名；每图 200,000 条目；16 图/窗口；单次查找 256 候选。超限文档不索引，且**永不阻塞编辑**。
- 前提：`project.read` + 可信项目。重载/停用/运行时失败即丢图，且不用旧版本文档应答。

### 3.5 Provider 体系

`[[contributes.providers]]` 的 kinds：`definition / line-markers / completion / inline-completion / code-actions / semantic-tokens / hover / inlay-hints / diagnostics / hover-append`。按文件语言匹配才调用。

关键行为：

- **预算**：编辑路径 50 ms；用户主动导航（definition/implementation/type-definition）500 ms/2 s（装订线用的 implementation 仍 50 ms）；每个声明该 kind 的插件同时被问，**各自都有全预算**。
- **同实例串行**：providers 与 commands/events/views 共享一个实例与内存（可用上次检查结果应答），但也排队——**长命令/事件处理器会把排在后面的 provider 拖到 50 ms 丢弃**。命令与事件处理器要短。
- **`completion_list` + `incomplete: true`（API 1.16）**：动态构造的补全（如 GORM findByTitle）可声明不完整，继续输入时再次询问。
- **`hover-append`（API 1.24）**：延迟悬停文档，**官方点名用途「可能超出编辑路径预算的工作，比如翻译文档」**。原始鼠标 tooltip 出现后才跑；可收到语言服务器未合并的 hover 标记（≤16 KiB）而非编辑器缓冲区；返回 ≤16 KiB Markdown 追加。需要 `code.semantics` 授权 + 可信项目，至多 4 个 provider。背景调用有界、关闭/过期的悬停结果被丢弃。
- **`refresh_line_markers(path)`（API 1.24）**：line-markers 可先答缓存，缓存更新后由 timer/命令/事件主动触发重问（传 `None` 为全部已声明语言），各窗口可见编辑器 400 ms 去抖后重查，隐藏标签页显示时再查；旧标记保留到新答案到达。
- **`refresh_rendered_docs(path)`（API 1.25）**：渲染文档同理。
- 保存文件会让同项目根、同声明语言的可见编辑器重查 line-markers——**跨文件构建的标记随保存更新**。
- 其他：`semantic-tokens`（LSP token kind/modifier，≤65536/文档，编辑后重问）；`editorTabTitles`（API 1.26 纯文本标签标题）；`file_actions`（quick fix 创建/重命名/删除文件，一个可撤销工作区编辑）。

### 3.6 可直接白嫖的宿主能力

| API | 版本 | 用途 | 对我们的价值 |
|---|---|---|---|
| `Project::symbols(query, limit)` | 1.3 | 宿主内存模糊符号搜索（无需 LSP）：名字/camelCase/容器/UTF-16 位置，查询 ≤256B，上限 1000 | **现成项目符号索引**，可与自研索引互补/兜底 |
| `Project::search_text(query, limit)` | 1.4 | 可取消的 Find in Files（含未保存文档与排除项），≤10000 匹配 | 定向扫描利器（mybatis-helper/ruyimg 都用它） |
| `Project::find_files(glob, limit)` | — | 项目相对 glob，尊重 .gitignore，截止前停止返回错误而非 trap | 窄 glob 扫描（php-annotations 用它） |
| `host::begin_task(title, cancellable)` | — | 后台任务；开着时**调用可跑 60 s 而非 5 s**，fuel 随 `report` 续期 | **官方长任务通道** |
| `host::begin_detached_task(id, title)` | 1.26 | 跨调用保持的进度任务，阻止闲置回收（不延长单次时间与 CPU 预算），每插件至多 4 个 | 索引预热/重建的骨架 |
| `host::call_budget()` | 1.26 | 当前调用剩余 answer_ms / interrupt_ms（毫秒） | **预算守卫**：大扫描前查余量，留 300ms 收尾（ruyimg 做法） |
| `Project::refresh_line_markers(path)` | 1.24 | 缓存更新后主动刷新装订线 | 冷热分流的官方配套 |
| `host::locale()` / `appearance()` | — / 1.26 | IDE 语言（`zh-CN`）/ 亮暗外观 | 中文文案与配色自适应 |
| `host::storage` / `host::fs::plugin_dir()` | — / 1.3 | 键值（64MiB）/ 私有目录（无额度说明，官方推荐放缓存） | 索引持久化 |
| `host::set_inline_labels` / `set_*_decorations` | 1.25 等 | 行内短标签（1–8 字）、装饰、markdown 悬停卡片、可操作卡片 | 行内参数提示等 |
| `host::publish_diagnostics` | — | 发布诊断（可标 source/unnecessary/deprecated） | 弃用提示、注解诊断 |
| `host::set_context` + `when` 子句 | — | `plugin.<id>.<key>` 上下文键，`when = "workspaceContains:composer.json"` 等 | 条件化菜单/状态栏 |
| `host::begin_task` 内的 `host::start_fetch` | 1.26 | 异步 HTTP（`poll/cancel`，不阻塞调用） | 在线文档查询不卡 provider |
| `host::output_append(channel, text)` | 1.4 | 只读 Output 标签页，32 通道 × 1MiB 环形缓冲 | 调试/索引日志独立面板 |

### 3.7 贡献点全清单（选型索引）

`commands / themes / iconThemes / languages / languageServers / runDetectors / runConfigurations / javaAgents / devices / skills / mcpTools / snippets / providers / secrets / secretGroups / menus / keymaps / statusBar / settings / views / projectViewPanes / customEditors / editorPanels / overlays / caretEffects / progressBar / runAnything / dialogs / webTabs / runConfigTypes / cloneSources / fileIcons / fileTemplates / projectGenerators / commitChecks / serverCommands / mergeEditor / urlHandlers`（API 见官方文档 §2）。

对 PHP 助手特别相关：`snippets`（PHP 代码片段）、`fileTemplates`（**PHP 的 `$PACKAGE$` 由宿主按 Composer PSR-4 映射自动推断**）、`statusBar`（我们已有翻译覆盖率）、`settings`（API 1.26 可设 `group = "languages"` 挂到「Languages & Frameworks」下）、`mcpTools`（向 agent 暴露工具）、`views`/`editorPanels`（文档面板）。

### 3.8 本地化与设置

- **`locales/<tag>.json`**（如 `zh-CN.json`）：英文源文本→翻译的键值表，自动作用于清单的命令/视图/状态栏/设置/文件模板标题与视图内文本；`openidea-plugin check` 校验格式。**插件自己构建的文本**（通知、错误、html 体）不被翻译，用 `host::locale()` 自行判断。
- **设置**：`[contributes.settings]` 的 `schema` 生成 Settings › Plugins 页（可搜索、项目可覆盖）；API 1.3 起支持多页 `pages`、分组、`array` 增删排序、`actions` 按钮；API 1.26 起 `group = "plugins" | "languages" | "tools"` 可挂到「Languages & Frameworks」或「Tools」。值用 `host::setting*` 读，`settings-changed` 事件感知变化。

### 3.9 多版本兼容（发版纪律）

- `engines.openidea` 逐版本收窄到组件实际构建所针对的 API；OpenIDEA 装「它能加载的最新版」。**旧 IDE 用户因此永远拿得到最后一个适配版**——这是登记机制鼓励的行为，发新 API 版本时不要删旧 `[[versions]]`。
- 三段式 semver 是硬要求（`0.6.0.1` 四段会 CI 失败且装不上——mybatis-helper 实录）。
- 包签名（Ed25519）+ SHA-256 双重校验；`openidea-plugin check` 与安装检查同款，**必须进 CI**。

---

## 4. 标杆插件技术实现方案（可借鉴的做法）

### 4.1 aritti 系列——monorepo 工程化范本（`arnaud-ritti/openidea-plugins`）

- **组织**：29 个插件在 `plugins/<name>/` 各自独立 crate（各带空 `[workspace]`、`Cargo.lock`、`plugin.toml`、`src/lib.rs`），共享 `crates/ui-kit`、`crates/spring-text` 走 path 依赖。SDK 钉 rev，release 开 `opt-level="s"` / `lto` / `strip` / `panic="abort"`。
- **发版**：`ci.yml` 按改动路径反查矩阵构建并校版本；`release-please` + `release.yml` 按 `<name>-v<version>` 执行 `openidea-plugin build / pack / check` 签名并**自动向登记仓库提 PR**。测试用 `MockHost` 与 `wasm-smoke`。
- **能力哲学**：最小声明；可降级的进 `optional` 并处理 `Error::Denied`（例：`ignore` 必选 `project.read/editor.read/editor.write/events/storage`，可选 `process:git/vcs.read/project.write`）。
- **性能细节**：dotenv 用 1s `SCAN_BUDGET` + backlog 续扫；热诊断只读缓存。
- **可借鉴**：我们已是单仓单插件，但「release 瘦身 + check 进 CI + 能力分级降级 + 扫描预算续扫」可整体吸收。

### 4.2 allon2.mybatis-helper——索引导航类教科书（`allon2/mybatis-helper`）

- **架构**：单核 `src/lib.rs`（约 4700 行）+ `kotlin.rs` + `tests.rs`（MockHost 97 测）+ `locales/zh-CN.json`。**冷热双路径**：热路径 `DocumentIndexer::index` 单文档零 I/O 产出 `ns:/stmt:/xstmt:/tstmt:/rm:/sql:/type:/prop:#` 八类键；冷路径 Providers 走 `find_files→search_text→begin_task` 兜底。
- **缓存语义（重要）**：搜索失败/取消属 **uncertain miss——不缓存**，下次即重试；确证空集属 **proven miss——缓存 8 s**，相关文件变更立即清空。`storage` 持久化正向索引 + clean-exit 标记，读时重验。
- **性能手法**：parsed 按 `(len, FNV-1a)` + `Rc` 共享缓存（限 256）；单次调用限 8 查 / 16 点 / 16 类型；打开 XML 即登记 namespace 并调 `refresh_line_markers(None)`。
- **踩坑录（登记 toml 注释即血泪史）**：
  1. SDK `text::position()` 是 **O(n)/次**——扫描器逐调用导致 O(n²)，在大类上烧光 5e9 fuel 崩溃。修法：单调游标单遍扫描（自建 `Positions` 维护 UTF-16 列）。
  2. Java 文本块 `"""…"""` 含全角标点时按字节判标识符 → 死循环烧 fuel。修法：整字符判 + 文本块整体词法化。
  3. 40 类运行时类型产生 **3.9 万个死锚点**撑爆宿主导航关联预算。修法：过滤运行时接收者。
  4. 重载方法互相跳转。修法：XML 侧独立 `xstmt:` 键隔离。
  5. 索引未就绪时的查找失败被缓存 → 箭头消失。修法：uncertain miss 不缓存 + XML 打开即登记 + 全量 refresh。
- **可借鉴**：我们的声明扫描引擎与它是同构问题——以上每条都直接适用（详见第 5 节 P0/P1）。

### 4.3 woshijxh.go-chinese-document——文档数据组织（`woshijxh/go-chinese-document`）

- **架构**：`src/{lib,search,settings_sync}.rs`、`data/{mod,docs}.rs`、`hover/{mod,lexer,imports,resolve,card,gomod}.rs` + Go 工具 `tools/builddocs`。**构建期**把 180 个标准库 HTML + 21 个框架中文文档 JSON（**69,201 条**）生成为**排序静态表** `ENTRIES: &[Entry]`，运行期 `binary_search_by` 二分查找 O(log n)。
- **悬停链**：单文件 ≤2MiB 才处理 → lexer（跳过字符串/注释）→ imports（按包名解析真实包）→ resolve（深度 ≤8：变量/字段链/调用链/内嵌/type switch，不中即 None）→ 二分 → `card::render`（**≤16 KiB**，保示例代码块闭围栏）。
- **按需策略**：文档全量静态嵌入（不懒加载），仅词法/推断按需；47MB 生成的 `docs.rs` 经 `opt-level="s"`+lto+strip 编为 23MB wasm，zip 后包 5.2MB。
- **其他**：SearchProvider（`go-docs` 自定义搜索分类，分词打分）；监听 `settings-changed` 改 `.openidea/settings.toml`（**改前备份 + toml 解析校验**）。无补全 provider。
- **可借鉴**：我们的内置函数表已是「编译期嵌入双表」，可进一步向「排序静态表 + 二分」演进；卡片 16KiB 上限与闭围栏规则值得核对我们的悬浮卡片规范。

### 4.4 yzPeedro/laravel-openidea——大项目性能（`yzPeedro/laravel-openidea`）

- **架构**：50+ 模块（`php.rs`、`index/*`、`indexer.rs`、`eloquent.rs`、`projectfiles.rs`、`panels.rs`、`hubtabs.rs`）。**自研零依赖词法扫描器**（跳过注释/heredoc，识别 `#[Attribute]`、Blade 区间、调用链 `chain/chain_head`），非完整语法树。41 类 `RefKind` 惰性构建缓存，经 `DocumentIndexer` 产定义/引用/装订线边图。
- **性能设计**：按路径精准失效（`RefKind::affected_by`）；**时间片扫描** `EVENT_SLICE=250ms / WARM_SLICE=1500ms / PROVIDER_SLICE=60ms`。
- **其他**：Eloquent 链式/闭包参数推导；Hub 面板用独立 `web/hub.html` + `[[contributes.customEditors]]`——**为绕开宿主 CSP 拦截内联脚本**。
- **可借鉴**：时间片预算与按路径精准失效，直接对应我们的「索引冷热分流」；注解/属性识别与我们的注解支持互补。

### 4.5 xshiyun.php-annotations——PHP 注解解析（`xshiyun/PHP-Annotations-for-OpenIDEA`）

- **架构**：`src/lib.rs` + `src/php.rs`。字节级词法解析 `declare`、分组 `use`、别名、docblock `@Annotation`、`#[Attribute]` 及参数表达式。
- **索引**：4 组窄 glob（`**/Annotation/*.php` 等，上限 3000）+ 60s TTL，未命中走 PSR-4 与 `vendor/<vendor>/<pkg>/src/` 兜底。
- **编辑预算**：严守 50 ms 软预算 / 500 ms 硬中断。`plan_import` 补 `use` 时**自动避让重名**（生成 `Route2`）并保持 `declare(strict_types=1)` 首位。
- **可借鉴**：我们注解快速修复的 import 插入逻辑可对照打磨；注解参数内 `Foo::class` 直接跳转的交互。

### 4.6 NukeBoy.openidea-composer——缓存与网络韧性（`NukeBoy/openidea-composer`）

- **架构**：解析 `composer.json`/`composer.lock`/`installed.json`；把 Packagist 包名存为有序 `blob+offsets` **二分索引落盘 `host::fs::plugin_dir()`**；批量查询 Packagist/MITRE/OSV。
- **网络**：支持 `If-Modified-Since`（304）、`Retry-After` 退避、gzip 失败降 `identity` 重试。
- **UI**：纯 Rust 拼 `Body::Html` 并转义内联 JSON；适配 `--openidea-*` 主题变量。
- **可借鉴**：内置函数表/文档数据的落盘缓存格式与网络韧性模式。

### 4.7 konakona.laravel-facades——低成本巧招（`54853315/openidea-laravel-facades`）

解析 `vendor/laravel/framework/src/Illuminate/Support/Facades/Facade.php::defaultAliases()` 与 `config/app.php`，写入带 `@generated` 标记的 `_ide_helper.php`（每行一条 `class_alias`），供内置 Intelephense 索引——**借桩文件消除全局别名未定义报错**。无写权限时自动回退 `process:tee` / `process:php`，绝不覆盖外部生成文件。
**可借鉴**：ThinkPHP/Laravel 项目里全局函数/别名的「桩文件」方案，可能比我们全自研索引更省。

### 4.8 UI/面板三家（视图实现的边界经验）

- **stock-ticker**（`absolutelyZero/openidea-plugin-stock-ticker`）：Rust 负责抓取/解析/持久化/定时，免构建 `web/index.html` 只渲染与上报可见性；JSON 协议带 `v:1`、`reqId`/`generation` 防乱序。**实测宿主 WebView 吞掉 HTML5 `dragover/drop`，改用 `mousedown/mousemove/mouseup` 实现拖拽排序**；用 `visibilitychange` + `host::schedule` 替代 `setInterval`，失败指数退避（上限 60 s），拒权即暂停并 `host::open_permissions()` 引导。
- **universal-viewer**（`haiyoucuv/openidea-universal-viewer`）：薄 Rust 壳 + React/Vite 前端；10 个 `binary=true` 的 `[[contributes.customEditors]]` 共用一个 `web/index.html`，按格式懒加载并内置离线 WASM；`document.readRange` 单次上限 1 MiB，大文件 6 路并发分片；Vite 构建剥离 HTML 的 `crossorigin` 属性防加载失败；同步亮暗主题 CSS 变量。
- **markdown-live-preview**（`mitsuk-maksim/openidea-markdown-live-preview`）：Rust 侧 `pulldown-cmark` 解析标题锚点行 + 缩放 + 24 槽历史，前端 CodeMirror 单栏预览，UTF-16 偏移增量同步；`Transaction.compose` 合并编辑并检测磁盘 `stale` 降级本地草稿；`host::fs::plugin_dir` 读写。

---

## 5. 后期优化路线（按优先级，可勾选）

> 结合 0.5.28 现状（声明扫描引擎重写 + 索引冷热分流 + 内置方法表）。每项给出动机、做法、参考、验收。完成后在 `☐` 打勾并注明版本。

### P0 —— 预算与索引的正确性/稳定性（先修隐性风险）

- ✅ **P0-1 杜绝循环内 `position()`**：按 mybatis-helper 教训，审查声明扫描引擎与项目符号解析（receiver.rs / 声明扫描）中所有 `text::position()` 调用，循环内改为单遍单调游标（UTF-16 列）。*验收*：真实大项目（qolai.com，43,999 文件）回归无 fuel 崩溃；新增线性复杂度测试（参考其 MockHost 做法）。
- ✅ **P0-2 大扫描接入官方长任务通道**：索引预热/重建/全量 reindex 走 `host::begin_task`（60 s 预算 + fuel 随 report 续期）或 `begin_detached_task`（跨调用）；调用前 `host::call_budget()` 留 300 ms 收尾余量。*验收*：大项目索引不再出现「exceeded its CPU budget」；任务进度可见可取消。 *〔0.6.0 落地（begin_task 60s + call_budget 守卫 + 三档时间片）〕*
- ✅ **P0-3 缓存 miss 分级**：索引/符号查询区分 uncertain miss（查找失败/取消/索引未就绪 → **不缓存**）与 proven miss（确证无此符号 → 短 TTL 缓存，文件变更即清）。*验收*：索引未就绪时悬停/跳转不出现「永久查不到」，索引就绪后自动恢复。 *〔0.6.0 落地（PSR-4 与 common files 双路 miss 三态分级 + 契约测试）〕*
- ✅ **P0-4 死锚点过滤**：审查我们发布/索引的锚点，运行时类型（如 `Map/List/String` 接收者）不再产出锚点，防宿主导航关联预算耗尽。*验收*：大项目索引条目数下降且无功能回归。 *〔0.5.22 已落地（运行时类型不出锚点）〕*

### P1 —— 索引架构升级（性能与能力双收益）

- ✅ **P1-1 评估改走官方 `DocumentIndexer`**：把跨文件类常量/方法/注解跳转的关联发布为 `definitions/references/aliases/markers`，换取「宿主内存解析、Find Usages、Rename」三件套。注意限额（2MiB/文档、4096 边/文档、20 万/图）与「锚点精确覆盖名字」要求。*验收*：跨文件跳转的查找不再触发插件调用；Find Usages 可用。 *〔0.5.18 已落地；0.6.0 锚点合规审查通过（Find Usages/Rename 真机验证待做）〕*
- ✅ **P1-2 索引落盘 `plugin_dir()`**：把持久化索引从 `storage`（64MiB）迁到 `host::fs::plugin_dir()`（官方推荐放缓存），配 clean-exit 标记 + 读时重验 + `(len, FNV-1a)` 文件哈希增量。*验收*：重启后索引免全量重建；storage 占用显著下降。 *〔0.6.0 落地（plugin_dir + storage 一次性迁移 + 上限翻倍）〕*
- ✅ **P1-3 缓存驱动刷新**：索引更新后调 `Project::refresh_line_markers(None)`，行内提示/装订线从缓存秒回。*验收*：索引就绪时标记即时出现，无等待下一编辑。 *〔0.6.0 落地（line-markers provider + 事件路径 refresh_line_markers）〕*
- ✅ **P1-4 时间片 + 精准失效**：学习 laravel-openidea：事件扫描 250ms / 预热 1500ms / provider 60ms 三档时间片，按路径 `affected_by` 精准失效。*验收*：编辑大项目无可感知卡顿。 *〔0.6.0 落地（三档时间片常量 + 去抖表随文件精准失效）〕*

### P2 —— 文档数据与功能扩展（差异化）

- ✅ **P2-1 内置函数表演进**：向「构建期排序静态表 + 二分查找」演进（go-chinese-document 模式），并评估落盘 `plugin_dir` 的 blob+offsets 格式（composer 模式）。*验收*：悬停路径内存与耗时下降，包体积不失控。 *〔已具备（0.5.x 起即编译期排序静态表 + 二分）〕*
- ✅ **P2-2 悬停卡片加固**：核对我们的卡片渲染是否满足 ≤16 KiB、代码块围栏必闭合、字符串/注释内短路、>2MiB 文件短路。*验收*：超长文档悬停不破版。 *〔0.6.0 整体检查落地：60KiB 上限在宿主 64KiB 内、截断补闭围栏、2MiB 短路与掩码短路已具备〕*
- ✅ **P2-3 `hover-append` 延迟汉化/重文档**：官方点名「翻译文档」场景——原 tooltip 先显示，中文补充文档后到。需要 `code.semantics`（可选能力、优雅降级）。*验收*：未授权时基础悬停不受影响；授权后长文档翻译不占 50 ms 预算。 *〔0.6.0 落地（hover-append 追加内置函数中文段，code.semantics 可选）〕*
- ✅ **P2-4 白嫖 `Project::symbols()`**：项目符号搜索/跳转在自研索引未就绪时用宿主 `symbols()` 兜底（或与 `code.semantics` 的 `lsp_document_symbols` 结合）。*验收*：冷启动首次跳转也能给出结果。 *〔已具备（symbols_matching 走宿主内存搜索）〕*
- ✅ **P2-5 动态补全**：内置函数/成员补全用 `completion_list` + `incomplete: true`（API 1.16）做按需续查。*验收*：大补全列表不一次性构造。 *〔0.6.0 落地（completion_list + incomplete 契约测试）〕*
- ✅ **P2-6 注解 import 插入打磨**：对照 php-annotations 的 `plan_import`（避重名生成别名、保 `declare(strict_types=1)` 首位）。*验收*：重名类导入不冲突。 *〔已具备（撞名起别名 + 安全插入点）〕*
- ✅ **P2-7 全局别名桩文件（评估）**：ThinkPHP/Laravel 全局函数/门面别名参考 `_ide_helper.php` 桩文件方案，降低「未定义符号」误报。*验收*：qolai.com 项目误报下降、无副作用。 *〔0.6.0 落地（generate-helper-stub 命令，绝不覆盖外部文件）〕*
- ☐ **P2-8 面板化文档（评估）**：中文文档检索/目录用 `[[contributes.views]]`（right/bottom + 独立 `web/` HTML，避开 CSP；拖拽用鼠标事件；定时用 `host::schedule` + visibilitychange）或 `Body::Html` + `--openidea-*` 主题变量。*验收*：面板可搜索、可跳转、亮暗主题正确。

### P3 —— 工程化与曝光

- ✅ **P3-1 测试补强**：MockHost 增加「线性复杂度」「miss 分级重试」「UTF-8/全角边界」回归用例（对抗测试规范见 DEVELOPMENT.md §7）。 *〔0.6.0 落地（miss 分级/多字节/线性复杂度回归用例）〕*
- ✅ **P3-2 发布流水线**：release 配置 `opt-level="s"`/lto/strip/panic="abort"`；`openidea-plugin check` 纳入 CI；参考 aritti 的「tag → 签名 → 登记 PR 自动创建」。*验收*：发版人工步骤减少且可回滚。 *〔已具备且经 0.6.0 发版实战（check 进 CI、打包工具须与 engines 匹配）〕*
- ☐ **P3-3 曝光位**：关注 `featured.toml` 上线后申请精选；补 `[[screenshots]]`（API 1.26，随包 5 张）；`suggest` 增补 `composer.lock`、`think`（如 ThinkPHP 项目特征文件）等。*验收*：市场页信息完整。
- ☐ **P3-4 设置归类**：`[contributes.settings] group = "languages"`（API 1.26）挂到「Languages & Frameworks」；补 `locales/zh-CN.json` 覆盖残余英文文案；设置变更事件热生效。

---

## 6. 关键 API 速查表

| API | 版本 | 一句话用途 |
|---|---|---|
| `host::begin_task` / `begin_detached_task` | — / 1.26 | 长任务通道（60 s + fuel 续期）/ 跨调用进度 |
| `host::call_budget()` | 1.26 | 查本次调用剩余预算，防超时丢结果 |
| `host::fs::plugin_dir()` | 1.3 | 私有缓存目录（免授权、跨重启存活） |
| `Project::symbols(query, limit)` | 1.3 | 宿主内存符号模糊搜索 |
| `Project::search_text` / `find_files` | 1.4 / — | 可取消全文搜索 / 窄 glob 找文件 |
| `Project::refresh_line_markers(path)` | 1.24 | 缓存更新后刷新装订线 |
| `[[contributes.documentIndexers]]` | 1.2 | 后台跨文件关联（定义/引用/别名/标记） |
| `Providers::completion_list` + `incomplete` | 1.16 | 增量动态补全 |
| `hover-append` provider | 1.24 | 延迟悬停文档（翻译/重文档追加） |
| `code.semantics` 能力 | 1.21 | 向语言服务器要 definition/hover/documentSymbols |
| `host::start_fetch` | 1.26 | 异步 HTTP（poll/cancel） |
| `host::locale()` / `appearance()` | — / 1.26 | UI 语言 / 亮暗外观 |
| `host::set_inline_labels` 等装饰 | 1.25 | 行内短标签与编辑器装饰 |
| `locales/<tag>.json` | — | 清单文本自动本地化 |
| `settings.group = "languages"` | 1.26 | 设置页挂到 Languages & Frameworks |
| `[[contributes.mcpTools]]` / `skills` | 1.4 / 1.15 | 向 coding agent 暴露工具 / 技能 |
| `[[screenshots]]` / `suggest` | 1.26 / — | 市场截图 / 「为此项目推荐」 |

---

## 7. 参考链接

- 官方插件文档（权威）：`l0ng-ai/openidea` 仓库 [`plugins/README.md`](https://github.com/l0ng-ai/openidea/blob/main/plugins/README.md)、[`plugins/indexing.md`](https://github.com/l0ng-ai/openidea/blob/main/plugins/indexing.md)、[`plugins/themes.md`](https://github.com/l0ng-ai/openidea/blob/main/plugins/themes.md)
- 登记仓库与规范：[`l0ng-ai/openidea-plugins`](https://github.com/l0ng-ai/openidea-plugins)（README 含发布流程、规则、密钥与撤销）
- 市场索引数据：[`index` release](https://github.com/l0ng-ai/openidea-plugins/releases/tag/index)（`index.json` / `catalog.json` / 各包）
- 官方示例插件：`l0ng-ai/openidea` 仓库 `crates/ide-plugin/tests/fixtures/*`（indexer / timers / hover-append / ext-owner 等，契约测试可跑：`cargo test -p ide-host --test integration plugin_indexing::`）
- 标杆插件源码：见第 2 节表格各仓库地址
- 本地快照（临时）：`D:\phpEnv\www\work\` 下 `oi-plugins-readme.md`、`oi-indexing.md`、`index.json`、`catalog.json`、`featured-tmls.json`（含各插件登记 toml 原文）

---

*本文由生态研究沉淀（2026-12-25）。优化项落地后请更新第 5 节勾选状态并回填版本号。*
