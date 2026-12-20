# OpenIDEA 插件开发指南（AI 协作版）

> 本项目（PHP 中文助手）的开发经验沉淀：OpenIDEA 插件模型的关键事实、本项目架构与规范、数据管线、发布纪律与踩坑录。
> 供人类开发者与 AI 编码代理共用——**动手改代码前先读完本文**，能避开绝大多数已知的坑。

## 1. 项目速览

| | |
|---|---|
| 定位 | PHP 中文助手：内置函数中文文档悬浮与补全、中文签名帮助、注解支持（补全/跳转/悬停/快速修复/诊断/reindex）、弃用函数诊断、行内参数名提示、PHPDoc 片段、源码卡片、翻译覆盖率状态栏 |
| 形态 | OpenIDEA 原生 WebAssembly 插件（Rust SDK → `wasm32-wasip2`），包名 `xy-jx.chinese-php-document`（市场发布者前缀），显示名「PHP 中文助手」 |
| 数据 | 中文：`php/doc-zh`（官方译本）；英文原文兜底：`php/doc-en`；均固定提交 + SHA-256 校验 |
| 构建 | Node.js 20+（数据管线）+ Rust stable（WASM）；CI 全托管，产物 `.oiplugin` |
| 版本 | `plugin.toml` / `Cargo.toml` / `package.json` / `Cargo.lock` **四源必须一致**（见 §5） |

```
plugin.toml                     清单：能力、providers（5 种）、reindex 命令、settings schema
settings.schema.json            设置项 hideLspHover（默认 false）
icon.svg                        插件图标（≤16 KiB，官方净化）
snippets/php.json               PHPDoc/类/函数 中文占位片段（contributes.snippets）
src/lib.rs                      入口：mod 声明 + register_plugin!（providers/hover/diagnostics/language_features/inlay_hints）
src/app.rs                      核心状态、Plugin 生命周期、设置同步、翻译覆盖率状态栏
src/capability/                 能力层（SDK trait 实现）
  hover.rs                      悬浮编排：注解 → 内置文档 → 常量/超全局 → 源码卡
  providers.rs                  补全（注解 + 内置函数）/ 跳转 / 代码动作 / 诊断（注解 + 弃用函数）
  signature.rs                  中文签名帮助（signature-help）
  inlay.rs                      行内参数名提示（inlay-hints）
src/content/                    内容生成层
  docs.rs                       文档表封装（include!）+ 内容选择 + 翻译计数
  card.rs                       卡片渲染（签名→摘要→参数→来源）
  source.rs                     源码卡片查询（项目符号索引 + vendor 兜底）
  signature.rs                  签名解析（参数名/类型/默认值 + 调用点参数定位）
  deprecated.rs                 弃用/移除函数表（诊断 + 中文替代建议）
src/parse/                      解析层
  php_scan.rs                   PHP 词法扫描（命名空间/use/类/docblock 注解 + 作用域跟踪）
  call.rs                       PHP 调用点识别（一次分词给出函数调用与任意标识符）
  receiver.rs                   接收者消歧：$x->/Foo::/$this-> → 类短名
  source_docs.rs                定义行 + docblock 结构化解析（摘要/参数/返回/标注）
src/support/                    支撑层
  annotation.rs                 项目注解类索引 + 导入辅助
  settings_sync.rs              项目 .openidea/settings.toml 的 features 增删
  text.rs                       Range/位置工具（各层复用）
scripts/fetch-manual.mjs        下载并校验 doc-zh / doc-en 归档
scripts/build-docs.mjs          DocBook → Markdown 双表（中文 + 英文原文）
scripts/refentry.mjs            refentry 渲染器（签名/章节/参见/xi:include）
scripts/entities.mjs            实体展开（DTD 与 XML 两种定义风格）
scripts/release-version.mjs     四源版本校验（CI 第一步）
scripts/prerelease.mjs          发布前一键检查（8 项，全绿才打 tag）
data/                           生成物：functions.rs、functions_en.rs、builtins.rs（gitignore）
```

**分层依赖（无环）**：`capability` → `app` → `content`/`support` → `parse`/`support::text`。
能力层通过 trait impl 依赖 app 状态类型，app 不反向依赖能力层。

## 2. OpenIDEA 插件模型——必须知道的事实

这些是踩坑验证过的**硬约束**，不要试图绕过：

1. **悬浮合并顺序不可控**。宿主固定「语言服务器内容在上、插件内容以分隔线追加在下」（`hover.wit` 原文），插件 API 无法调换或替换。要“只显示汉化”只能走第 2 条。
2. **`[languageServers.<name>].features` 是唯一开关**。写进项目的 `.openidea/settings.toml` 可把 `hover` 从服务器能力里移除（其余 23 项保留）；整体替换语义（空列表=全部）；窗口加载设置时生效（需重开项目）。
3. **`language_server_request` 禁止标准 LSP 方法**。`textDocument/*`、`workspace/*` 一律 `Error::Invalid`，只能发服务器自定义方法。想“代查服务器的 hover/definition”不可行。
4. **Provider 预算**：结果 > ~50 ms 丢弃、500 ms 强制中断。避免整表解析、长 IPC 连发；高频结果要缓存。
5. **能力模型**：hover/补全等 provider 无需能力；`project.read`（低）、`project.write`（高）、`events`（低）用于源码卡片与开关；`lsp:<server>`、`ide.commands`、`fs.write:` 均为高风险。缺能力返回 `Error::Denied`，应降级而非崩溃。
6. **设置**：`[contributes.settings] schema = "settings.schema.json"` 自动生成设置页；`host::setting_bool("key")` 读取（项目覆盖全局）；`settings-changed` 事件（`Event::Other { kind: "settings-changed", … }`）在开关变化时唤醒插件。
7. **测试**：`MockHost::install()` 后才能在 `cargo test` 里调用 `host::*`（否则 panic "no mock host"）；`mock.set_setting(key, "true")` 注入设置值。纯逻辑尽量抽成无宿主依赖的函数直接测。
8. **清单即合同**：`plugin.toml` 引用的每个文件（schema、语言定义、图标）都必须进打包暂存目录，`openidea-plugin check` 缺一个就拒绝整个包。未知顶层字段直接报错——字段名必须与官方 manifest 文档一致（`change-notes` 不是 `change_notes`）。
   **专业清单字段**（对照 `plugins/official/*` 与 `docs/zh/plugins/manifest.mdx`）：`homepage`（插件详情页链接；缺省时市场回退到登记条目的 `repository`）、`change-notes`（详情页「新功能」，格式 `0.4.5 — 要点。0.4.1 — 要点。…`，多版本压成一条字符串）、`icon`/`icon-dark`（SVG ≤16 KiB，禁脚本/外链/`foreignObject`，净化失败整包拒绝；`icon` 要求 `engines.openidea ≥ ^1.2`）。官方示例插件大多不带 icon，有 icon 更醒目但非必须。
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

### 4.5 注解支持（自研，补全/跳转/悬停/快速修复/诊断 + reindex）

- **扫描器** `parse/php_scan.rs`：单遍词法状态机，跳过字符串/heredoc/注释，抓命名空间、`use`（含分组/别名）、类声明、docblock 里的 `@Name` 引用。非完整 PHP 解析器，只覆盖插件所需最小面。
- **类解析**（0.5.14 起，`app.rs::class_info_cached`）：**废除全量注解索引**，按需走项目符号索引（`project.symbols`，nucleo 模糊、内存索引、覆盖 vendor）挑同名类声明 → 读该文件扫 FQN/`is_annotation`/docblock 摘要。TTL 缓存 60s（`ClassCache`，键=路径\0小写短名）。
  挑选规则（0.5.16 审核 P2 后收紧）：`expected_fqn` **精确命中**始终可用（显式限定引用的唯一出路）；**唯一短名兜底**只在 `short_fallback`（原名非限定且未 `use` 导入，`app::short_fallback_allowed`）时启用，且只指向注解类（`@Annotation`/`#[Attribute]`，旧索引 `find()` 的真实范围）——
  `@\Vendor\Route` / `@\Route`（前导 `\` = 全局限定名）**绝不**改写/跳转到同短名的无关类（曾同时毁掉定义与导入快修：丢命名空间 + 伪装已解析）。PSR-4/vendor **路径兜底**命中后同样校验文件声明的 FQN（`declared_fqn_matches`，同路径不同命名空间不算命中）。补全要全部候选（`class_infos_cached`）。
- **能力**：
  | provider | 行为 |
  |---|---|
  | `completion` | `@` 后补全注解类，自动补 `use`（撞名起别名）。来源：项目符号索引按前缀（短名尾巴查询 + 真实 FQN 前缀过滤，**限定名输入** `@Vendor\X\Rou` 同样命中）+ 当前文档已有注解引用（空查询契约返回空，靠后者兜底）；见过的注解（`seen_annotations`）排序加成；解析预算 ≤20 个名字 |
  | `definition` | 注解名/参数值跳转（`Foo::class`、`callback="exec"`） |
  | `hover` | 注解 FQN + 文件 + docblock 摘要（**优先于**函数/符号卡片） |
  | `code-actions` | 未导入注解的 `Import annotation` 快速修复 |
  | `diagnostics` | 无法解析的注解报 `unknown-annotation` 警告。三重门控：① 只对**类名形态**（短名首字母大写）告警——`@fixme` 等口头标记不报；② **文档级信号**（文档里有真注解类）或 **项目落点探测**（`ANNOTATION_GLOBS` 限深扫描到 `@Annotation`/`#[Attribute` 类，含现代 `Attribute/` 目录，TTL 缓存）——不用注解的项目不刷屏（旧索引 `is_empty()` 早退的等价物，0.5.14 曾漏掉此门控） |
- **命令** `reindex`：清空类/定义/源码缓存（无全量索引可重建，清完即按需解析；`app.rs::run_command`）。
- **性能**：每个 provider 恰好 1 次 `scan()`，跨层传 `&PhpScan` 复用，不重复全文扫描；类解析逐候选读单文件（≤8），TTL 内零重复。
- 标准 PHPDoc 标签（`@param`/`@return`/`@see`/`@phpstan-*` 等）不视为注解引用。

### 4.6 补全 / 签名帮助 / 行内提示 / 弃用诊断

- **内置函数补全**（`capability/providers.rs`）：代码区按标识符前缀匹配 `BUILTIN_NAMES`，给出中文一句话摘要（`first_line_summary` 从文档 Markdown 取首个非围栏正文行）。docblock 里的 `@` 仍走注解补全，二者在 `completion` 里分流。
- **中文签名帮助**（`capability/signature.rs` + `content/signature.rs`）：`LanguageFeatures::signature_help` 从调用点定位函数名，解析文档围栏签名（`content/signature.rs::parse_signature`）拆出参数名/类型/默认值，生成 `SignatureHelp`。**注意**：文档围栏首行是 `<?php`（触发高亮），签名在其后——解析要跳过 `<?` 开头的行。
- **行内参数名提示**（`capability/inlay.rs`）：`InlayHints::inlay_hints` 在区间内找 `name(` 调用，按 `arg_start_offsets` 切参数（跳过前导空白、跳过嵌套调用），给每个实参前插 `参数名:` 提示。
- **弃用函数诊断**（`content/deprecated.rs` + `capability/providers.rs`）：扫描 `标识符(` 形态的调用点查弃用表（27 项：`each`/`mysql_query`/`create_function`…），报 `deprecated-function` 警告 + 中文替代建议。与注解诊断独立，**总在跑**。
- **PHPDoc 片段**（`snippets/php.json`）：纯数据贡献点，8 个中文占位模板；CI staging 必须拷 `snippets/`（清单引用即入包）。
- **翻译覆盖率状态栏**（`app.rs::set_coverage_status`）：`activate` 时按 `translated_count()/BUILTIN_NAMES.len()` 算百分比，`host::set_status_item` 显示「中译 xx%」。

## 5. 开发与发布流程（速查）

### 5.1 日常开发循环

```sh
npm ci --ignore-scripts && npm test      # 纯函数与管线测试
node scripts/fetch-manual.mjs            # 数据源下载校验（打印三个目录）
node scripts/build-docs.mjs --source <zh> --en-source <en> --en-entities <ents> --out data
cargo test                               # 需先生成 data/（include! 依赖）
cargo build --locked --release --target wasm32-wasip2   # 本地验证 wasm 构建
```

- 改悬浮/卡片逻辑后**用真实 IDE 验证**（`examples/demo.php` + 业务项目场景），卡片规范见 §3。
- 数据构建产物不入库（`data/`）；升级数据源要重核 NOTICE.md 署名与许可。

### 5.2 版本与提交纪律

- **版本四源同步**：`plugin.toml`、`Cargo.toml`、`package.json`，并 `cargo generate-lockfile` 后提交
  `Cargo.lock`（根包版本不一致时云端 `--locked` 直接失败；`release-version.mjs` 会在 CI 第一步拦住）。
- 提交信息：`feat:/fix:/docs:/chore:` + 中文标题 + 正文写清“为什么”；功能与版本分开提交。
- push / tag / Release / 市场 PR 属于外发动作，先征得用户确认。

#### 发布前检查清单（打 tag 前逐项过，避免反复发布）

反复发布 = 发一个 → 审核/使用发现 bug → 再发一个补丁。**每次补丁都是对用户的二次打扰**。
**一键跑全量检查**：

```sh
node scripts/prerelease.mjs    # 全绿才放行打 tag；有 ❌ 就先修
```

脚本覆盖下列各项（对应手动检查）：

0. **数据演练**：取最新上游译文并建表（`fetch-manual` → `build-docs`），保证「测的 == 发的」；
   条目骤降由 `scripts/data-baseline.json` 护栏拦截（有意重组后更新基线）。
1. **全量测试**：`cargo test` + `npm test` 全绿；`cargo clippy --all-targets` 零告警。
2. **`openidea-plugin check`** 通过（清单/图标/组件）。
3. **版本四源一致**（`plugin.toml`/`Cargo.toml`/`package.json`/`Cargo.lock` 根包）。
4. **工作树干净**、无密钥/生成物入库。
5. **清单引用文件齐全**（schema/icon/wasm 都存在）。
6. **编辑产出类功能必须“真应用编辑断言结果文本”**：补全的 `additional_edits`、quick fix 的
   `edits`，测试要把编辑套回源码、断言最终文本，而不是只断言编辑列表。只验列表会漏掉
   “插入点错误导致文本写坏”这类 bug（0.5.0 的 `use` 插到 PHP 块外就是这么漏掉的）。
7. **边界优先于主路径**：空/首次/无前缀/无上下文的输入要专门测（无已有 `use`、无 namespace、
   无 `<?php`、trait use、闭包 use、多名字 use、use function/const、前导反斜杠……）。
   审核者最先打的就是这些点。导入边角矩阵见 `parse/php_scan` 与 `support/annotation` 的 edge 测试。
- **对抗夹具先行**（新能力上线前）：误用形态（同名方法/别名）、Unicode 边界、调用形态混淆
  三类夹具按 §5.2 第 11 项写进功能提交，别等审核者来补。
- **对抗资产与编译期保证**（0.5.13 起）：审核复现一律沉淀到 `tests/fixtures/adversarial/*.php`
  （头部 `// expect-code-actions/-diagnostics: N` 声明预期，跑公共 provider 校验）；固定种子
  多字节 fuzz 覆盖扫描/调用分类/定义过滤（300+ 轮不 panic）。crate 级
  `deny(clippy::indexing_slicing)`：手写游标模块显式 `allow` 并注明理由，新代码一律
  `get()`/`floor_char_boundary`——UTF-8 切片类错误从"测得出"变"编不过"。
8. **产出会写文件的，验“写完还能读”**：settings 改写、导入编辑，写出后用真解析器/真编辑器
   语义再读一遍，非法即拒（参考 `settings_sync` 的写前校验）。
9. **CI 自身也要被测**：改 `.github/workflows/` 后跑 `npm test`（含工作流约束用例）；涉及
   GitHub API 的分支（如 contents PUT）注意**已存在文件必须传 blob sha**，2 次以上发布才会踩到。
10. **自问一句**：“审核者/用户拿到这个包，最先在哪挑出毛病？”——那个点现在就补测试或补防御。
11. **发布前对抗演练（0.5.8–0.5.10 审查循环的教训：P2 全落在新特性上）**：每个新能力上线前按
    审核者口味写 1~2 个对抗夹具——误用形态（同名方法/别名）、Unicode 边界（多字节名字、
    长度恰落字符中间的切片）、调用形态混淆（裸调用 vs `->`/`::` vs **声明 / `new`**）——
    走公共 provider 真应用
    验证（套回编辑/断言结果文本，同 §7）。**新功能三问**：调用形态有没有混淆？字节切片安全吗
    （`str::get` 不是 `[..]`）？README/能力表同步了吗？三问恰好对应 0.5.10 的三个 P2。
12. **字节切片扫描**（发版硬闸，UTF-8 切片坑已复发 3 次）：跑
    `rg -n "\[[A-Za-z_][^\]]*\.\.|\[\.\.[A-Za-z]" src -g "*.rs"`，逐条确认索引来自
    扫描器/`find` 边界或有 `get()` / `floor_char_boundary` 守卫；凡「长度/窗口算术」
    式索引（`end - 4096`、`name.len()` 之类）一律改边界安全写法后才放行。

### 5.3 发布（GitHub Release，CI 自动签名）

```sh
git push origin main
git tag -a vX.Y.Z -m "vX.Y.Z: 一句话主题" && git push origin vX.Y.Z
```

CI 流程：版本四源校验 → npm 测试 → 数据构建（doc-zh + doc-en 双归档校验）→ WASM → 官方
`check` → **签名 `pack`**（secret `PLUGIN_SIGNING_KEY` 存在时用发布者私钥签名；缺失则未签名+告警）→
`check` 包 → SHA256SUMS → 创建 GitHub Release（`.oiplugin`、`SHA256SUMS`、`coverage.json`、`toolchain.txt`…）。

发布后验证：

1. 下载 `.oiplugin`（zip）解包，确认 `SIGNATURE.json` 的 publisher 与公钥；
2. `openidea-plugin check <包>` 通过；
3. 真机安装走一遍 §7 的 IDE 验证清单。

**标签不覆盖**：Release 不重建；只有构建失败且未产出 Release 时才可删除远端标签重打（`git tag -d` + `git push origin :refs/tags/X.Y.Z` 后重新打）。

**发布即自动提审**：Release 创建成功后，`registry-pr` 任务会自动向登记仓库提市场 PR——
同步 fork → 取 Release 的 `SHA256SUMS` 哈希 → 追加 `[[versions]]`（保留已有版本条目）→
建分支 `release-vX.Y.Z` → 开 PR。需要一次性配置 secret **`PLUGIN_PR_TOKEN`**
（GitHub PAT，`public_repo` 权限即可；缺失时任务跳过并告警，可按 §5.4 手动补交）。

### 5.4 插件市场登记（l0ng-ai/openidea-plugins）

一次性准备（已完成，登记条目随版本更新于 `marketplace/plugins/`）：

| 项 | 位置 |
|---|---|
| 发布者 id | `xy-jx`（插件 id：`xy-jx.chinese-php-document`） |
| 私钥 | 项目根 `xy-jx.key`（`.gitignore` 的 `*.key` 排除，**绝不提交**；异地备份） |
| 公钥 | `marketplace/publishers/xy-jx.toml`（已登记） |
| CI 密钥 | GitHub secret `PLUGIN_SIGNING_KEY` = 私钥全文（签名打包） |
| CI 密钥 | GitHub secret `PLUGIN_PR_TOKEN` = PAT（自动提审 PR，`public_repo` 权限） |

每发一版**全自动**（打 tag 即可）：`registry-pr` 任务取 Release 哈希 → 追加 `[[versions]]` →
向登记仓库开 PR。人工只剩：打 tag、跟进 PR 审核意见、合并后确认收录（检查方法见 §5.4 末）。
手动兜底（自动化不可用时，模板在 `marketplace/`）：

1. 从 Release 的 `SHA256SUMS` 取新包哈希；
2. 在 `marketplace/plugins/xy-jx.chinese-php-document.toml` 追加一段
   `[[versions]]`（version / package URL / sha256），旧版本保留；
3. 向登记仓库提 PR（`publishers/` 首次才需要）；其 CI 校验哈希、签名与 `check`，
   合并后约一小时进市场索引，用户在 设置 › 插件 › 插件市场 安装。

**API 操作凭据**（无 `gh`、无 token 环境变量时）：`git credential fill`（stdin 写
`protocol=https\nhost=github.com\n`）取凭据管理器缓存的 token，再用
`curl -K <临时配置文件>` 调 REST API——token 只进临时配置文件（用完删），不进
命令行与输出。适用：改 PR 标题、发/删评论、开关 PR、查 checks。

**收录检查**（三层）：① PR 是否 Merged（`l0ng-ai/openidea-plugins/pulls`）；
② `curl -sI https://raw.githubusercontent.com/l0ng-ai/openidea-plugins/main/plugins/xy-jx.chinese-php-document.toml` 200 = 已登记；
③ `curl -s https://github.com/l0ng-ai/openidea/releases/latest/download/plugins-index.json | grep -c "xy-jx.chinese-php-document"` 有输出 = 已进市场索引；
最终以 设置 › 插件 › 插件市场 可搜到为准（齿轮菜单 › 重新扫描插件可跳过每日轮询）。

**PR 维护**：① 自动 PR 与历史 PR 重叠时**折进同一线程**（在目标 PR 追加 `[[versions]]`，关掉兄弟 PR 注明 folded），不要开多个 supersede 让审核者反复重读；② PR 显示 `mergeable_state=dirty` 时按 §6「登记 PR 冲突」rebase，别等 maintainer；③ 自动评论机器人（CodeRabbit）只看 diff，误报时回复 main 上的文件直链 + 前序 PR 链接澄清即可。

### 5.6 市场审核经验（两轮 P2 实战）

审核者会用 **SDK MockHost 回调 + 真 TOML 解析器**做黑盒验证，重点是「合法输入不得被写坏」：

- **等价写法全都要认**：TOML 的引号键（`"features"`）、引号表头、空格点号（`[a . b]`）、无空格等价形，语义相同就必须就地改写，否则会追加出重复键/表 → 整个 settings 层被 IDE 忽略、殃及无关设置。
- **写前用真解析器校验**：手写校验查不出语义重复；`toml` crate（或等价）解析失败就放弃写入。
- **畸形输入不许吞内容**：空值、未闭合数组会让“值跨度”扫描吃到文件尾——必须拒绝改写而不是替换。
- **多行字符串/续行里的伪语句**不是语句；改写要跳过；**行尾风格**（CRLF）保持原样。
- **认不出的合法布局宁可不动**：点号键、行内表等直接跳过并提示手动配置。
- **回归矩阵**：等价拼写做全组合往返测试（6×4）；每个审核病形一个最小复现用例；备份还原做字节级断言。
- **PR 线程维护**：修复说明逐条对应审核用例；多版本折进同一 PR（`git push` 到 PR 分支追加 `[[versions]]`），自动产生的兄弟 PR 关闭注明 folded，避免多个 supersede 让审核者反复重读。

### 5.5 本地签名演练与 CLI

```sh
openidea-plugin keygen xy-jx.key          # 一次性（已有则跳过）
openidea-plugin build                     # cargo wasm + 清单 check
openidea-plugin pack . --key xy-jx.key --publisher xy-jx
openidea-plugin check <id>-<version>.oiplugin
```

CLI 本机构建（官方只发 Linux 预编译版）：
`cargo install --locked --git https://github.com/l0ng-ai/openidea --tag v0.1.55 ide-host --bin openidea-plugin`；
需要较新 stable（≥1.96），过旧先 `rustup update stable`。

### 5.7 端到端发布流程（一张图走完）

```
改代码 → node scripts/prerelease.mjs（全绿才继续）
   ↓
git commit（功能与版本分开）
   ↓
四源升版 + cargo generate-lockfile + release-version.mjs 校验
   ↓
git tag -a vX.Y.Z && git push origin main vX.Y.Z
   ↓
CI：测试 → 数据构建 → WASM → check/pack/check → GitHub Release
   ↓
registry-pr 自动开登记 PR（或手动折进现有 PR 同线程）
   ↓
回复审核意见（逐条对应）→ 等 maintainer 合并
   ↓
合并后验证三层收录（PR Merged → registry main 有条目 → 索引收录）
```

**失败回路**：审核挑出 bug → 修 + `prerelease.mjs` 全绿 → 新 patch 版本 → 折进同一登记 PR。
不要开多个 supersede PR。

## 6. 踩坑录（Gotchas）

| 坑 | 事实与对策 |
|---|---|
| 签名/代码没语法高亮 | 代码围栏内容必须以 `<?php` 开头，否则渲染器按纯文本；声明式签名 + `{}` 才可解析 |
| `--locked` 构建失败 | 版本号变更后忘记同步 `Cargo.lock` 根包版本；`release-version.mjs` 已四源校验 |
| 打包被 `check` 拒绝 | manifest 引用的文件（如 `settings.schema.json`）没拷进 staging；引用即必须入包 |
| 市场审核要 README 理由 | 规则要求 README 说明「做什么 + 为何需要每项高风险能力」；能力表单独成节（「能力声明」），不要只埋在功能描述里。README 里不得写与能力矛盾的承诺（如「不读取项目文件」） |
| Rust UTF-8 切片 panic | `text[..n]` 按字节切中文会崩，用 `text.get(..n)` / `floor_char_boundary`；比较用 `eq_ignore_ascii_case`。**已复发 3 次**（0.5.8 usages.rs、0.5.10 `php_scan.rs` 的 `cursor_in_docblock` 窗口 `end-4096`——悬浮热路径反复崩溃）：**发版前必跑 §5.2 第 12 项的字节切片扫描**，多字节文本 + 窗口/长度算术是标准夹具。同族：批量往含 BOM 的 `.rs` 前插行会把 BOM 挤到第 2 行（Rust 报 unknown start of token），改完剥行首 BOM |
| `?->` 后缀识别 | `strip_suffix("->")` 会截断 `?->`，先匹配 `?->` |
| 实体解析漏定义 | doc-zh 用 DTD `<!ENTITY>`，doc-en 用 `<entity name>` XML 风格，扩展级 `reference/*/entities.ent` 也要收；两种都要解析 |
| xi:include 解析 | 语料里有 7 种 xpointer：裸 ID、`id()/refsect1[@role=…]`（`/*`、`/.` 后缀）、谓词 `//db:elem[db:sub[text()='v']]`、位置 `…/descendant::db:elem[N]`、同名后代；跨页目标需全树登记 `xml:id` 后按需补解析 |
| `@return` 泛型 | `array<int, string> desc` 首词按空格拆会断在逗号后，含逗号尾缀时不拆 |
| MockHost 缺失 | 直接调 `host::*` 的单测会 panic，先 `MockHost::install()` |
| xmldom API | `childNodes` 不可展开迭代，用 `firstChild/nextSibling` 遍历 |
| 文档构建断言 | 剩余尾注（`JSON 函数` 类别脚注）按“含 `###` 的完整条目末行”识别才安全 |
| 改写用户 TOML | 必须以**完整值/表**为单位（多行数组整块替换、逐行注释备份可还原）；表头要识别 `["quoted"]` 等价键；**写入前校验**（重复表头、悬挂续行、括号/引号闭合），不合法即放弃写入。非法 settings 层会被 OpenIDEA 整层忽略，殃及无关设置 |
| 悬浮顺序 | 插件永远在语言服务器之后；要置顶只能隐藏服务器 hover（§2.2） |
| **登记 PR 冲突** | 自动 `registry-pr` 的 fork 基线可能旧（`merge-upstream` 失败被 `\|\| true` 吞掉）；追加新版本会与上游 main 已合并的条目**同文件尾部冲突**（`mergeable_state=dirty`）。对策：用 git data API 把分支 rebase 到上游 main head（新 blob→base_tree 新树→parent=main head 新 commit→force 更新 ref），内容= main 文件 + 新 `[[versions]]` |
| **`use` 插入点写坏文件** | 生成 `use`/导入编辑时，插入点不能是 0——无已有导入时会写到 `<?php` 之前。安全点优先级：开放标签 → `declare` → `namespace` → 已有 `use`；**找不到就拒写**。测试要把编辑**套回源码断言结果文本**（见 §5.2 检查清单第 3 条） |
| **contents PUT 缺 sha** | GitHub API 更新**已存在**文件必须带 blob `sha`，否则 422 `sha wasn't supplied`；首次发布（文件新建）不暴露，**第 2 次发布才踩**。对策：先查分支上现有文件的 sha 再 PUT |
| **本地市场缓存过期** | IDE 用 `AppData\Roaming\ai.l0ng.openidea\plugins\market-index.json` 做签名校验与下载数展示；缓存旧会导致 `unknown publisher` 拒装、下载数不更新。对策：设置›插件›齿轮›**重新扫描插件**，或直接用最新官方索引替换该文件（旧的备份） |
| **工作流测试断言过严** | `tests/release-workflow.test.mjs` 用正则锁死 staging 拷贝行；新增清单引用文件（如 icon）会挂 tag 构建。对策：断言「关键文件都在」而非「行完全一致」，新增引用文件时同步放宽断言 |
| **CodeRabbit 看 diff 不看仓库** | 只审 PR 改动文件，会误报「缺 publisher 注册」（其实早于前序 PR 合并进 main）。对策：回复贴 main 上的文件直链 + 前序 PR 链接澄清，不必改代码 |
| **重构丢测试** | 按目录重组模块时，原 `lib.rs` 内的 `mod tests` 会被整体替换掉。对策：重构前后比对 `cargo test -- --list` 数量，丢失的集成测试就近迁入新模块 |
| **PowerShell 引号地狱** | 含反引号/中文/多行的文本替换别用 `String.Replace` 一行流；**内联 `node -e "…"` 同样必坏**（`\"`、`[]`、正则、模板串都会被 PS 拆散，一次会话踩了 5 次）：一律写项目同级 `work\*.cjs`（不落 C 盘）跑完即删。同环境连带坑：`rg -n ""` 空模式参数被 PS 吞掉、路径被当正则（报 unrecognized escape sequence），正则参数用单引号；读 UTF-8 源码用 read/rg 或 `Get-Content -Encoding UTF8`（默认 ANSI 乱码、行数对不上）；`npm` 被执行策略拦（npm.ps1）改用 `npm.cmd` |
| **批量外发脚本误伤自身** | 自动化批处理（关 PR/评论/推送）的对象必须写**显式 ID 清单**，禁止按标题/名字模糊匹配——本次先给 #661 改名含「0.5.7」再按标题批量关 PR，把 #661 自己误关。对策：ID 写死进脚本，执行前打印将作用的对象人工核对，事后核对终态；误伤补救=重开 + 删误发评论；**清理/收尾放最后且 try/finally**（一次 `rmSync` 抛错把回复+折叠主流程中断，被迫重跑） |
| **调用形态判定不能反着来** | 「接收者解析不出」≠ 裸全局调用：`parent::mbereg(` 的 parent 解析返回 `None` 曾被当全局调用给改名，`function mbereg(` **声明**的括号也曾被当调用——只改一边直接改坏代码（审核 P2）。对策：函数表类特性按**语法形态**判定（名字前缀非 `->`/`?->`/`::`/`$`、限定名 `Foo\` 排除、前一词非 `function`/`new`），改名编辑再加「项目无同名定义 + 非导入别名（`fn_imports`）」确认。**白名单式确认是终局**——黑名单枚举形态永远有下一个（`->`/声明/`parent::`/`$var` 连续三轮被打出） |
| **逐键热路径裸查重活** | 签名帮助/行内提示**每次按键**触发 `find_definition`（查符号→读文件→全文抽定义）且无缓存，真实项目「常量方法很慢」+ 500ms 超时（用户实测：41 次调用 17 次错误、12 次编辑器结果超时）。对策：逐键/逐悬停的 provider 查询一律 TTL 缓存（`definition_cached`）+ 预算护栏；新增热路径先问「谁会逐键调它」 |
| **registry 自动 PR 积压** | 每打一个 tag，`registry-pr` 就自动向登记仓库开一条 `release-vX.Y.Z` PR；与手工汇总 PR 叠加会积压（本次 #661+#683–#687+#691 共 7 条开放，维护者翻了 3 条才审完）。对策：收敛 listing 后**立即关闭被取代的 PR**（每条留言写清去向），任何时刻只留一条待审 listing；给维护者的整合回复发在保留的那条上 |
| **折叠/合并时序** | 把新版本条目推到**已被合并**的 PR 分支 = 孤儿提交，列表不生效（0.5.13 折叠比 #695 合并晚 20 分钟，白推一次还得补开 #754）。对策：折叠前查 PR `merged` 状态；已合并就基于合并后的 main **重建分支开新 PR**，并在旧线程留指引 |
| **`git commit -- <路径>` 漏未跟踪文件** | pathspec 提交只带**已跟踪**文件，新建的 `.rs`/`.mjs` 会静默漏掉（一次会话踩 2 次，build-docs 的 import 直接断）。对策：提交后必看 `git status` 是否还有 `??`；新建文件先 `git add` 再提交；或统一 `git add -A && git commit` |
| **事实表凭记忆写错** | `join` 被当弃用写进表（手册实为 implode 的**受支持别名**），连带误报弃用 + 错误改名 quickfix，审核 P2。对策：弃用/改名/速查/版本注记每条**对照 php.net 手册原文核实**再入表；`join` 之后不进任何弃用类表 |
| **全局函数表误伤同名方法** | 内置函数特性（弃用诊断/改名 quickfix）不区分调用形态时，`$query->join()`、`$collection->each()` 会被当全局函数处理——改名改坏代码或误报弃用。对策：函数表类特性**只对裸调用生效**（`receiver_before(...).is_none()` 才动作），`->`/`::` 一律跳过；宁可漏报不误报 |
| **来源链接 Windows 点不开** | 卡片「来源」发的是规范 `file:///D:/…`，但 IDE hover 的 `sourceLink` 把 `URL.pathname` 当路径——盘符 URL 的 pathname 按规范必带前导 `/`，实际打开 `/D:/…`（IDE 自家 agents `fileHref` 有剥斜杠一行、`IpcPath` 契约入参是 `C:/a/b`）。**插件端无绕行**（`sourceLink` 两个分支都产不出合法盘符路径）；已提 [l0ng-ai/openidea#9952](https://github.com/l0ng-ai/openidea/pull/9952)，IDE 合并更新后生效。macOS/Linux 与跳转定义（走 Location）不受影响 |
| **重新扫描报 `index: expected value at line 8 column 1`** | 与代理无关：`plugins\state.json` 的 `market_url` 被填成 GitHub 发布**页**（`releases/tag/…`）而非索引 JSON，GitHub HTML 前 7 行空白、第 8 行才是 `<!DOCTYPE html>`，serde_json 恰在 8:1 报 expected value。对策：`market_url` 置 `null` 回退官方索引，或填 `…/releases/latest/download/plugins-index.json` 这类**索引资产**地址（自建市场须发布 `plugins-index.json` 资产，发布页不行）。注意：IDE 仅在设置变更时写 state.json，运行中改文件需重启才生效；重启前勿动插件开关/主题，否则旧值写回 |
| **兜底策略必须按引用形态分权** | 「唯一短名」这类宽松兜底只属于**非限定**引用；显式限定（名字含 `\`）与已 `use` 导入的名字必须精确命中 FQN，否则 `@\Vendor\Route` 会被定义/导入快修改写到同短名无关类（0.5.15 审核 P2：丢命名空间 + 把未解析引用伪装成已解析——0.5.13 的 `find()` 也有此病，方案 B 放宽到普通类后被打出）。同族：兜底目标若旧实现有**范围限制**（旧索引只收注解类），放宽范围=引入新误报面，放开前先问「旧范围保护了什么」 |
| **wasm 单线程 actor 没有真后台** | 事件处理器里的长任务会把同线程的 hover 调用堵死（整队预热 24×RPC ≈ 数十秒 = 「半天出不来」的真根因）。长活必须**切片让出**（每轮 ≤1~2 任务，余量留队由后续事件消化）；`begin_task` 只是壳，不提供并行。 |
| **热路径禁止 O(n×锚点)** | `text::position` 每次全扫前文——多锚点循环用 `LineIndex`（行首二分）；`rfind("new")` 式全前缀回扫在含重复子串的文件上 O(n²)，直接烧穿 CPU fuel（5e9/次=崩溃）；邻近判定只吃间隔（空白/注释）。预提取同理：按符号**窗口截取**而非每符号全扫。 |
| **索引回调禁 commands/events-only API** | `host::open_editors` 文档写明仅限 commands/events；在 `DocumentIndexer::index` 里调用会把宿主打崩（0xc0000005 访问违例、故障模块 JIT 区、进程闪退）。跨上下文传状态用纯内存集合（热文件集）。 |
| **文档表分块压缩** | 逐条 gzip 只有 59%（条目内冗余小），48KB 分块达 21%——跨条重复的样板要靠分块吃。wasm 7.4MB→2.56MB，激活/重启实例化同步受益；块级一次解压、泄漏切片可保 `&'static str` API 不变。 |
| **占位/提示按「本次对象」触发** | 「后台补全中」挂「队列非空」时任何冷词都弹（变量/未知名全中招）；提示类 UX 的触发条件必须绑定本次对象，且**优先优化掉等待本身**而不是提示它（两次用户测试都判提示为噪声）。 |
| **导航预算 = 跳转弹药** | 宿主按光标处**引用锚点**解析跳转（`navigation_at`）：砍引用 = 伤跳转首屏。20 万关联总帽下按「是否打开」倾斜（打开文件全量、其余克制、定义/别名恒全量）；内置函数引用是死重（定义在手册不在项目）可剔。 |
| **GitHub API PR 评论端点** | PR 的会话评论走 `/repos/…/issues/N/comments`；`/pulls/N/comments` 是行内 review comment（缺 `commit_id`/`path` 直接 422 `No subschema in oneOf matched`）。同族坑：PowerShell `>` 重定向把 JSON 写成 UTF-16，node 再读就是带空格的乱码——API 落盘交给脚本自己 `writeFileSync`。 |
| **系统代理半死时 git push 连环 reset** | `git push` 报 `Recv failure: Connection was reset` 多半是系统代理（127.0.0.1:7897）半死；`git -c http.proxy= -c https.proxy= push` 直连可过。node fetch（undici）默认**不走**系统代理，同一时段 API 往往比 git 稳，发布期脚本（gh-api.cjs 类）优先走 API 而不是 git 传输。 |
| **文档缓存按 (path, 字节数) 键** | 同长度改写（如 `namespace App;`→花括号形态去尾填充）命中陈旧扫描，`use` 插到错误锚点、`php -l` 拒收——审核 P2（0.5.6）。对策：缓存键必须含**文档版本 + 文本指纹**（`app.rs::text_fingerprint`），文本一变必失效；回归测试要**同长度双版本**走 provider 全链并套回编辑断言结果文本（变异验证：退回旧键两条测试即红） |

## 7. 测试与验证约定

- **编辑产出必“真应用”**：凡返回 `TextEdit`/`additional_edits` 的功能（补全、quick fix、设置改写），
  测试要把编辑套回源码、断言**最终文本**，不能只断言编辑列表——插入点错误只在结果文本上暴露。
- **纯逻辑必测**：`support/settings_sync`（18 项：TOML 增删/备份还原/幂等/等价写法/畸形输入拒写）、`parse/php_scan`（9 项：扫描/导入/注解/参数）、`parse/call`（8 项）、`parse/source_docs`（13 项 docblock 结构）、`parse/receiver`（三种解析）、`refentry`（布局与 xi:include）、`release-version`（四源一致性）。
- **能力层集成测**：`capability/hover`（含 MockHost 的悬浮路径）、`content/card`（卡片渲染）、`content/docs`（表完整性/内容选择/常量/超全局）、`support/annotation`（导入判定 + **编辑应用回归**：首次导入/已有 use 对照/无安全点拒写）。
- **真实数据断言**：`cargo test` 校验双表有序、代表函数含中文且签名置顶、内置名单规模、署名存在。
- **当前规模**：143 项（`cargo test`）+ 27 项（`npm test`），分层就近放置。
- **IDE 手工清单**（发版前）：内置函数中文卡片（`strlen`/`json_encode`）；未翻译内置显示英文原文；自定义函数卡片含参数描述与返回值；同名方法按接收者消歧；注解补全/跳转/悬停/快速修复/未知警告；reindex 命令；开关切换后重开项目生效；来源链接可点击。

## 8. AI 协作约定

给后续 AI 编码代理的硬规则：

1. **先读本文与 README/NOTICE**，再动代码；OpenIDEA 行为疑问先查 §2 事实清单，再查官方文档（openidea.sh/zh/plugins/*），不要凭感觉调 API。
2. **每处行为改动带测试**；跑 `npm test` + `cargo test`（含数据构建）全绿才算完成；不许“构建通过就当功能可用”。
3. **版本/标签**：不擅自打 tag 或发布；版本变更必须四源同步（含 `Cargo.lock`）。push/tag/Release 属于外发动作，先征得用户确认。
4. **数据管线**：上游随发布自动取最新（`scripts/fetch-manual.mjs` 解析默认分支 HEAD，按提交号内容寻址下载，提交号记入 `toolchain.txt` 溯源）；应急钉回用 `DOC_ZH_REV`/`DOC_EN_REV` 环境变量（上游故障时保发布）；条目连续性由 `scripts/data-baseline.json` 护栏（骤降即拦，有意重组后更新基线）；发布前 `prerelease.mjs` 先跑数据演练，本地验证与发布产物同源。改动管线后必须重新核对 `NOTICE.md` 的署名与许可，CC BY 署名（译者名单每次构建写入 `data/coverage.json`）不可删。
5. **不删用户数据**：`settings_sync` 只动带标记的行；项目外文件、用户配置一律不碰；临时文件放**项目同级 `..\work\`**（不写 C 盘 `%TEMP%`）用完清理——取数归档/解包（数百 MB）、脚本、克隆都在那里。
6. **改动边界**：生成物（`data/`、`dist/`、`target/`）不入库；不引入原生编译依赖（npm 只用纯 JS）；不猜 URL，官方手册链接按 `manual/zh|en/<id>.php` 规则生成。
7. **数据表与逻辑分离**：静态查表数据（弃用函数、超全局、关键字、服务器列表等）一律声明为模块级 `const XXX: &[(&str, …)]`，查找函数只做 lookup；**禁止在 `match`/`if` 里嵌字面量数据表**。新增项只改表不改逻辑，表头注释写清分组与排序约定。
8. **失败时**：优先给出可复现的本地命令与最小用例；CI 失败先对照 §6 表格，再看 `release-version`/`check` 的报错文本。

## 9. 参考

- 官方插件文档：https://openidea.sh/zh/plugins/quickstart.md 、`manifest`、`capabilities`、`language-features`、`lifecycle`
- SDK：`l0ng-ai/openidea` 仓库 `sdk/rust/openidea-plugin`（rev 见 `Cargo.toml`）与 `wit/`
- 数据源许可：见 [NOTICE.md](NOTICE.md)（CC BY 3.0+ 译者署名、SDK Apache-2.0）
- 发布产物与覆盖率：GitHub Release 的 `coverage.json` / `toolchain.txt` / `SHA256SUMS`

