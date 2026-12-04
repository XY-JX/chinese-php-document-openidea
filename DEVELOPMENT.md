# OpenIDEA 插件开发指南（AI 协作版）

> 本项目（PHP 中文文档悬浮插件）的开发经验沉淀：OpenIDEA 插件模型的关键事实、本项目架构与规范、数据管线、发布纪律与踩坑录。
> 供人类开发者与 AI 编码代理共用——**动手改代码前先读完本文**，能避开绝大多数已知的坑。

## 1. 项目速览

| | |
|---|---|
| 定位 | PHP 内置函数离线中文文档悬浮；开关打开后隐藏语言服务器的英文悬浮，框架/自定义符号改从项目源码生成卡片 |
| 形态 | OpenIDEA 原生 WebAssembly 插件（Rust SDK → `wasm32-wasip2`），包名 `xy-jx.chinese-php-document`（市场发布者前缀） |
| 数据 | 中文：`php/doc-zh`（官方译本）；英文原文兜底：`php/doc-en`；均固定提交 + SHA-256 校验 |
| 构建 | Node.js 20+（数据管线）+ Rust stable（WASM）；CI 全托管，产物 `.oiplugin` |
| 版本 | `plugin.toml` / `Cargo.toml` / `package.json` / `Cargo.lock` **四源必须一致**（见 §5） |

```
plugin.toml            清单：能力、providers、settings schema、激活事件
settings.schema.json   设置项 hideLspHover（默认 false）
src/lib.rs             悬浮编排：三类卡片选择、缓存、事件同步
src/call.rs            PHP 调用点识别（一次分词同时给出函数调用与任意标识符）
src/receiver.rs        接收者消歧：$x->/Foo::/$this-> → 类短名
src/source_docs.rs     定义行 + docblock 结构化解析（摘要/参数/返回/标注）
src/settings_sync.rs   项目 .openidea/settings.toml 的 features 增删（纯函数 + 单测）
scripts/fetch-manual.mjs   下载并校验 doc-zh / doc-en 归档
scripts/build-docs.mjs     DocBook → Markdown 双表（中文 + 英文原文）
scripts/refentry.mjs       refentry 渲染器（签名/章节/参见/xi:include）
scripts/entities.mjs       实体展开（DTD 与 XML 两种定义风格）
scripts/release-version.mjs 四源版本校验（CI 第一步）
data/                  生成物：functions.rs、functions_en.rs、builtins.rs（gitignore）
```

## 2. OpenIDEA 插件模型——必须知道的事实

这些是踩坑验证过的**硬约束**，不要试图绕过：

1. **悬浮合并顺序不可控**。宿主固定「语言服务器内容在上、插件内容以分隔线追加在下」（`hover.wit` 原文），插件 API 无法调换或替换。要“只显示汉化”只能走第 2 条。
2. **`[languageServers.<name>].features` 是唯一开关**。写进项目的 `.openidea/settings.toml` 可把 `hover` 从服务器能力里移除（其余 23 项保留）；整体替换语义（空列表=全部）；窗口加载设置时生效（需重开项目）。
3. **`language_server_request` 禁止标准 LSP 方法**。`textDocument/*`、`workspace/*` 一律 `Error::Invalid`，只能发服务器自定义方法。想“代查服务器的 hover/definition”不可行。
4. **Provider 预算**：结果 > ~50 ms 丢弃、500 ms 强制中断。避免整表解析、长 IPC 连发；高频结果要缓存。
5. **能力模型**：hover/补全等 provider 无需能力；`project.read`（低）、`project.write`（高）、`events`（低）用于源码卡片与开关；`lsp:<server>`、`ide.commands`、`fs.write:` 均为高风险。缺能力返回 `Error::Denied`，应降级而非崩溃。
6. **设置**：`[contributes.settings] schema = "settings.schema.json"` 自动生成设置页；`host::setting_bool("key")` 读取（项目覆盖全局）；`settings-changed` 事件（`Event::Other { kind: "settings-changed", … }`）在开关变化时唤醒插件。
7. **测试**：`MockHost::install()` 后才能在 `cargo test` 里调用 `host::*`（否则 panic "no mock host"）；`mock.set_setting(key, "true")` 注入设置值。纯逻辑尽量抽成无宿主依赖的函数直接测。
8. **清单即合同**：`plugin.toml` 引用的每个文件（schema、语言定义、图标）都必须进打包暂存目录，`openidea-plugin check` 缺一个就拒绝整个包。
9. **API 版本**：本项目 `engines.openidea = "^1.18"`，SDK 固定 rev `ba880dac…`（v0.1.55）。签名包需发布者密钥（上市场时用）。
10. **能力 id 速查**（`crates/ide-lsp/src/caps.rs` 的 `features` 权威列表，共 24 项）：
    `completion`、`inline-completion`、`hover`、`signature-help`、`definition`、`declaration`、`type-definition`、`implementation`、`references`、`document-highlight`、`document-symbol`、`workspace-symbol`、`code-action`、`code-lens`、`rename`、`formatting`、`inlay-hint`、`semantic-tokens`、`document-link`、`call-hierarchy`、`type-hierarchy`、`folding-range`、`selection-range`、`diagnostics`

## 3. 悬浮卡片规范（三种类型统一）

```
[容器类名]                    ← 源码卡片的可选首行（类名）
```php
<?php                        ← 必须有 <?php 才会触发语法高亮！
function name(params): Type {}
```
──────────────              ← 分隔线
**一句话标题**               ← 中文标题 / docblock 首段摘要
参数：`type $a` · `type $b`  ← 速览 chips（一眼参数）
[正文段落…]                  ← 摘要其余段
### 参数                     ← 仅当有描述时；`类型 $名`：描述
### 返回值                   ← @return 类型 + 描述
- @see …                     ← 其余 docblock 标注
来源：[`path`](file:///abs)  ← 可点击；内置函数为官方手册链接
```

- 内置函数正文沿用官方中文章节：说明 / 参数 / 返回值 / 示例 / 注释 / 参见；跳过更新日志、错误章节。
- 签名用声明式：`function name(…): Type {}`；源码卡片保留 `public static` 等修饰符。
- 多候选（同名方法多实现）按**接收者消歧**（§4.3）过滤，最多 3 张卡；解析不出才全列。

## 4. 架构细节

### 4.1 双表数据（编译期嵌入）

- `DOCUMENTS`（中文，php/doc-zh）与 `DOCUMENTS_EN`（英文原文，php/doc-en）：有序静态表，二分查找；每条 Markdown 含签名→标题→章节→手册链接。
- `BUILTIN_NAMES`：doc-en 函数页文件名（连字符转下划线）∪ 已收录名，供兜底判断；`::` 方法页不入表。
- 选择逻辑：中文表命中 → 显示（开关无关）；未命中且开关开 → 英文原文（标注未翻译、链接英文手册站）→ 仍无则手册链接兜底；开关关且未翻译 → 不显示（服务器英文在上）。
- 生成物在 `data/`（gitignore）；**未生成前不能 `cargo test`**（`include!` 会失败）。

### 4.2 源码卡片（开关开、非内置符号）

- `host::projects()` + `symbols(name, 8)`（内存索引，不等 LSP）→ 最多 3 个同名候选 → `read_file` 提取定义行与 docblock。
- docblock 结构化：首段=标题、`@param type $name desc` 行、`@return`（首词为类型；`array<int, string>` 含空格不拆）、`@see` 等进标注行。
- 结果按 `(名称, 消歧类名)` 缓存（≤512 条）；`settings-changed` 时清空。
- 性能：单次分词（`call::analyze`）；索引查询 + ≤3 次读文件，典型 5–15 ms，缓存后 ~2 ms。

### 4.3 接收者消歧（receiver.rs）

`$var->` / `Name::` / `$this->` / `self::` 三种解析来源，类名按短名（`\` 后一段）匹配候选 `container`：

1. `$this`/`self` → 向上找最近的 `class/trait/interface/enum` 声明；
2. `Foo\Bar::` → 直接短名 `Bar`；
3. `$var` → 文件内最近的 `Type $var` 类型提示、`$var = new Type`、`@var Type` 三种模式（手写扫描，无正则依赖）。

命中 → 只显示匹配实现；未命中（无类型参数、继承来的方法等）→ 回退候选列表。**不做完整类型推导，不猜继承链**。

### 4.4 开关（hideLspHover）

- 设置 schema 声明 → `host::setting_bool` 读取（有缓存）。
- 变化时写项目 `.openidea/settings.toml`：给 5 个 PHP 语言服务器（intelephense/phpantom/phpactor/phoxite/devsense-php-ls，不含 laravel-lsp）的 `features` 去掉 `hover`；行内带 `# local.chinese-php-document:hide-lsp-hover` 标记。
- 关闭时**只撤自己的行**：有备份注释则还原用户原配置；本插件新建的整节（节头也带标记）一并移除。写前比对、无变化不落盘。

## 5. 开发工作流与发布纪律

```sh
npm ci --ignore-scripts && npm test      # 纯函数与管线测试
node scripts/fetch-manual.mjs            # 下载校验双归档（打印 source/en_source/en_entities）
node scripts/build-docs.mjs --source <zh> --en-source <en> --en-entities <ents> --out data
cargo test                               # 需先生成 data/
cargo build --locked --release --target wasm32-wasip2   # 本地验证 wasm 构建
```

发布（与 CI 完全一致的校验链）：

1. **改版本必须四源同步**：`plugin.toml`、`Cargo.toml`、`package.json`，并 `cargo generate-lockfile` 后提交 `Cargo.lock`（根包版本不一致时云端 `--locked` 直接失败——`release-version.mjs` 会在第一步拦住）。
2. 提交信息：`feat:/fix:/docs:/chore:` + 中文标题 + 正文写清“为什么”。功能与版本分开提交。
3. `git push origin main && git tag -a vX.Y.Z -m "…" && git push origin vX.Y.Z` → CI：版本四源校验 → 测试 → 数据构建 → WASM → 官方 `check`/`pack`/`check` → SHA256SUMS → GitHub Release。
4. 标签发布后**不覆盖**（Release 不重建）；构建失败且无 Release 时才可删除远端标签重打。
5. 上插件市场（未来）：改 id 为 `<publisher>.<name>` → `openidea-plugin keygen` → 签名打包 → 挂 Release → 给 `l0ng-ai/openidea-plugins` 提登记 PR。

## 6. 踩坑录（Gotchas）

| 坑 | 事实与对策 |
|---|---|
| 签名/代码没语法高亮 | 代码围栏内容必须以 `<?php` 开头，否则渲染器按纯文本；声明式签名 + `{}` 才可解析 |
| `--locked` 构建失败 | 版本号变更后忘记同步 `Cargo.lock` 根包版本；`release-version.mjs` 已四源校验 |
| 打包被 `check` 拒绝 | manifest 引用的文件（如 `settings.schema.json`）没拷进 staging；引用即必须入包 |
| Rust UTF-8 切片 panic | `text[..n]` 按字节切中文会崩，用 `text.get(..n)`；比较用 `eq_ignore_ascii_case` |
| `?->` 后缀识别 | `strip_suffix("->")` 会截断 `?->`，先匹配 `?->` |
| 实体解析漏定义 | doc-zh 用 DTD `<!ENTITY>`，doc-en 用 `<entity name>` XML 风格，扩展级 `reference/*/entities.ent` 也要收；两种都要解析 |
| xi:include 解析 | 语料里有 7 种 xpointer：裸 ID、`id()/refsect1[@role=…]`（`/*`、`/.` 后缀）、谓词 `//db:elem[db:sub[text()='v']]`、位置 `…/descendant::db:elem[N]`、同名后代；跨页目标需全树登记 `xml:id` 后按需补解析 |
| `@return` 泛型 | `array<int, string> desc` 首词按空格拆会断在逗号后，含逗号尾缀时不拆 |
| MockHost 缺失 | 直接调 `host::*` 的单测会 panic，先 `MockHost::install()` |
| xmldom API | `childNodes` 不可展开迭代，用 `firstChild/nextSibling` 遍历 |
| 文档构建断言 | 剩余尾注（`JSON 函数` 类别脚注）按“含 `###` 的完整条目末行”识别才安全 |
| 悬浮顺序 | 插件永远在语言服务器之后；要置顶只能隐藏服务器 hover（§2.2） |

## 7. 测试与验证约定

- **纯逻辑必测**：`settings_sync`（TOML 增删/备份还原/幂等）、`receiver`（三种解析）、`source_docs`（docblock 结构）、`refentry`（布局与 xi:include）、`release-version`（四源一致性）。
- **真实数据断言**：`cargo test` 校验双表有序、代表函数含中文且签名置顶、内置名单规模、署名存在。
- **IDE 手工清单**（发版前）：内置函数中文卡片（`strlen`/`json_encode`）；未翻译内置显示英文原文（如较新的 PHP 8.x 函数）；自定义函数卡片含参数描述与返回值；同名方法按接收者消歧；开关切换后重开项目生效；来源链接可点击。

## 8. AI 协作约定

给后续 AI 编码代理的硬规则：

1. **先读本文与 README/NOTICE**，再动代码；OpenIDEA 行为疑问先查 §2 事实清单，再查官方文档（openidea.sh/zh/plugins/*），不要凭感觉调 API。
2. **每处行为改动带测试**；跑 `npm test` + `cargo test`（含数据构建）全绿才算完成；不许“构建通过就当功能可用”。
3. **版本/标签**：不擅自打 tag 或发布；版本变更必须四源同步（含 `Cargo.lock`）。push/tag/Release 属于外发动作，先征得用户确认。
4. **数据管线**：上游固定提交与哈希写在 `scripts/fetch-manual.mjs`；升级数据源必须重新核对 `NOTICE.md` 的署名与许可，CC BY 署名（译者名单在 `data/coverage.json`）不可删。
5. **不删用户数据**：`settings_sync` 只动带标记的行；项目外文件、用户配置一律不碰；临时文件放 `%TEMP%` 用完清理。
6. **改动边界**：生成物（`data/`、`dist/`、`target/`）不入库；不引入原生编译依赖（npm 只用纯 JS）；不猜 URL，官方手册链接按 `manual/zh|en/<id>.php` 规则生成。
7. **失败时**：优先给出可复现的本地命令与最小用例；CI 失败先对照 §6 表格，再看 `release-version`/`check` 的报错文本。

## 9. 参考

- 官方插件文档：https://openidea.sh/zh/plugins/quickstart.md 、`manifest`、`capabilities`、`language-features`、`lifecycle`
- SDK：`l0ng-ai/openidea` 仓库 `sdk/rust/openidea-plugin`（rev 见 `Cargo.toml`）与 `wit/`
- 数据源许可：见 [NOTICE.md](NOTICE.md)（CC BY 3.0+ 译者署名、SDK Apache-2.0）
- 发布产物与覆盖率：GitHub Release 的 `coverage.json` / `toolchain.txt` / `SHA256SUMS`

