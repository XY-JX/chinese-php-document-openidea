//! 插件核心状态、生命周期与设置同步。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use openidea_plugin::host::Project;
use openidea_plugin::{
    Context, Error, Event, EventKind, Invocation, NotificationLevel, Plugin, StatusItem, host,
};

use crate::support::text::byte_range;
use crate::parse::call;
use crate::support::settings_sync;
use crate::content::source;

pub const MAX_DOCUMENT: usize = 2 * 1024 * 1024;
pub const MAX_MARKDOWN: usize = 60 * 1024;
pub const SETTING_HIDE_LSP: &str = "hideLspHover";
pub const SETTING_INLAY: &str = "showInlayHints";
pub const SETTINGS_PATH: &str = ".openidea/settings.toml";

/// PHP 关键字：不为这些词生成源码悬浮。
pub const PHP_KEYWORDS: &[&str] = &[
    "if", "else", "elseif", "foreach", "function", "return", "class", "new", "echo", "print",
    "include", "include_once", "require", "require_once", "while", "for", "switch", "case",
    "default", "break", "continue", "try", "catch", "finally", "throw", "yield", "match", "fn",
    "const", "static", "public", "private", "protected", "abstract", "final", "interface",
    "trait", "enum", "use", "namespace", "global", "isset", "unset", "empty", "list", "array",
    "exit", "die", "clone", "instanceof", "and", "or", "xor", "as", "do", "goto", "declare",
];

/// 源码卡片支持的其他语言（PHP 之外）；注释原样输出、不翻译。
pub const SUPPORTED_LANGUAGES: &[&str] = &[
    "python", "javascript", "typescript", "javascriptreact", "typescriptreact",
    "go", "rust", "java", "kotlin", "csharp", "cpp", "c", "ruby", "swift",
];

/// 插件核心状态：开关缓存、源码悬浮缓存、类解析缓存。
#[derive(Default)]
pub struct ChinesePhpDocument {
    /// 开关值缓存：None 表示未读取，settings-changed 时失效。
    pub(crate) hide_lsp: Cell<Option<bool>>,
    /// 源码悬浮缓存：同名符号不重复查索引与读文件。
    pub(crate) source_cache: RefCell<HashMap<String, Option<String>>>,
    /// 类符号解析缓存：(路径\0小写短名) → (构建时间, 同名类候选)。
    /// 按需从项目符号索引 + 文件扫描得出，不做全量走查（vendor 亦覆盖）。
    pub(crate) class_cache: RefCell<ClassCache>,
    /// 见过的注解（小写 FQN）：补全排序加成（自喂缓存，零发现成本）。
    pub(crate) seen_annotations: RefCell<std::collections::BTreeSet<String>>,
    /// 「项目在用注解」探测缓存：项目根 → (构建时间, 是否)。
    pub(crate) annotation_probe: RefCell<HashMap<String, (std::time::Instant, bool)>>,
    /// 解析缓存（扫描+分词一体）：一次指纹、一次解析，Rc 共享——
    /// 0.5.27 前两个缓存各哈希一遍全文、各深克隆一遍结果（2MB 文件每击 2~4ms 白耗）。
    pub(crate) parse_cache: RefCell<ParseSlot>,
    /// 用户代码弃用缓存：`(类短名\0函数名)` → (构建时间, 弃用消息)。
    pub(crate) deprecated_cache: RefCell<TtlCache>,
    /// 项目内用法缓存：函数名 → (构建时间, 卡片段)。
    pub(crate) usage_cache: RefCell<TtlCache>,
    /// 项目符号定义缓存：`(路径\0类\0名)` → (构建时间, 定义)。
    pub(crate) definition_cache: RefCell<DefinitionCache>,
    /// 弃用解析预算窗口（同用法预算：限次新 find_hits，缓存命中不计）。
    pub(crate) deprecated_budget: Cell<Option<(std::time::Instant, u32)>>,
    /// 待后台预热的项目查询（编辑路径冷缓存时入队，事件里消化）。
    pub(crate) pending_warm: RefCell<Vec<WarmJob>>,
    /// 文档索引回填的用法反向图（`DocumentIndexer` → hover 用法段秒出）。
    pub(crate) nav: RefCell<NavStore>,
    /// vendor 侧已发关联估计值（导航预算：vendor 封顶后归零，保用户代码的跳转弹药）。
    pub(crate) vendor_assoc: Cell<usize>,
    /// 首启引导已发（实例级；storage 可用时跨实例持久）。
    pub(crate) welcome_shown: Cell<bool>,
    /// 上次预热时刻（冷却：大项目上不能每开一个文件就跑一遍全量预热）。
    pub(crate) last_warm: Cell<Option<std::time::Instant>>,
    /// 上次快暖时刻（光标停稳触发；3s 微冷却）。
    pub(crate) last_quick: Cell<Option<std::time::Instant>>,
    /// 项目根缓存（索引期渲染「来源」相对路径用；每实例查一次）。
    pub(crate) cached_root: RefCell<Option<String>>,
    /// 符号查询前缀缓存：补全逐键触发 project.symbols，30s 内同前缀不重查。
    pub(crate) symbols_cache: RefCell<HashMap<String, (std::time::Instant, Vec<openidea_plugin::SymbolInfo>)>>,

    /// 热文件集（用户正在看/最近编辑过的路径）：导航预算向它们倾斜。
    /// **不**用 host::open_editors——该 API 仅限 commands/events 上下文，
    /// 在索引回调里调用会把宿主打崩（0.5.25 闪退根因，0xc0000005）。
    pub(crate) hot_files: RefCell<std::collections::HashSet<String>>,
}

/// 分词缓存槽：(path, 文档版本, 文本指纹) + 分词结果。
/// 解析缓存槽：(路径, 版本, 指纹, 扫描, 分词)。
type ParseSlot = Option<(String, u64, u64, Rc<crate::parse::php_scan::PhpScan>, Rc<Vec<crate::parse::call::Token>>)>;
/// TTL 字符串缓存槽：键 → (构建时间, 值)。
type TtlCache = HashMap<String, (std::time::Instant, Option<String>)>;
/// 定义缓存槽：键 → (构建时间, 结构化定义)。
type DefinitionCache = HashMap<String, (std::time::Instant, Option<crate::parse::source_docs::Definition>)>;
/// 类解析缓存槽：键（路径\0小写短名）→ (构建时间, 同名类候选)。
type ClassCache = HashMap<String, (std::time::Instant, Vec<ClassInfo>)>;

/// 各类缓存的统一 TTL。
pub(crate) const CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// 卡片装不下时截断而非丢弃——0.5.27 前超长 docblock 的函数反而整卡消失。
pub(crate) fn fit_markdown(md: String) -> String {
    if md.len() <= MAX_MARKDOWN {
        return md;
    }
    let mut cut = MAX_MARKDOWN.saturating_sub(64);
    while cut > 0 && !md.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut out = md[..cut].to_string();
    out.push_str("\n\n…（文档过长已截断）");
    out
}

/// 大文件降档阈值：诊断/行内提示在超过该体积时只做轻量活（导航数据不受影响）。
pub(crate) const LARGE_FILE_BYTES: usize = 256 * 1024;

/// 后台预热任务：编辑路径只读缓存，冷缓存项入队到这里，由 `warm_pending` 远程补齐。
/// 这是「编辑路径零远程查询」的关键：`project.symbols`/`read_file`/`search_text`
/// 在大项目上是 30~500ms 级（索引锁竞争），起步预算拦不住在途调用（0.5.19 p95 88.9ms）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WarmJob {
    /// 项目内用法样例（全文搜索）。
    Usages { doc_path: String, name: String },
    /// 定义 + 源码卡（符号解析 + 读文件，同批补齐两张缓存）。
    Definition { doc_path: String, name: String, preferred: Option<String> },
    /// 用户代码弃用解析（find_hits）。
    Deprecated { doc_path: String, name: String, preferred: Option<String> },
    /// 类候选解析（项目符号查类）。
    Classes { doc_path: String, name: String },
}

/// 用法反向图里的一条样例（索引时存好行文本，hover 展示不再读文件）。
#[derive(Clone, Debug)]
pub(crate) struct UsageSample {
    pub path: String,
    /// 1-based 行号（卡片展示与跳转用）。
    pub line_no: u32,
    pub line: String,
}

/// `DocumentIndexer` 回填的紧凑反向索引：键 → 用法样例。
/// 每键至多 [`NAV_PER_KEY`] 条样例、总量有软上限；`record` 按文件整体换血。
#[derive(Default)]
pub(crate) struct NavStore {
    /// 引用：键 → (总命中数, 样例（去重、截断）)。
    refs: HashMap<String, (usize, Vec<UsageSample>)>,
    /// 定义：键 → 样例（定位「N 处用法」的定义侧）。
    defs: HashMap<String, Vec<UsageSample>>,
    /// 文件 → 它贡献过的 (键, 引用条数)（record 时按此精确失效旧计数）。
    by_path: HashMap<String, Vec<(String, usize)>>,
    /// 裸名（小写）→ 相关键（`#` 后段或函数/类名），hover 按名字反查用法。
    by_name: HashMap<String, Vec<String>>,
    /// 持久化的裸名计数（storage 恢复）：图数据未覆盖时的兜底显示。
    persisted: HashMap<String, usize>,
    /// 定义卡预渲染：键 → (定义文件, 卡片 markdown)。索引期填充，跨文件 hover 首见即完整。
    def_cards: HashMap<String, (String, String)>,
}

/// 每键最多保留的用法样例数（卡片只展示少量，样例用于首屏可信度）。
const NAV_PER_KEY: usize = 24;
/// 全图软上限键数：超了停止接收新键（大项目防内存膨胀，宿主侧还有 200k 关联硬顶）。
const NAV_MAX_KEYS: usize = 50_000;

impl NavStore {
    /// 按文件整体换血：先撤掉该文件旧贡献（计数按当时条数回减），再并入新边。
    pub(crate) fn record(&mut self, path: &str, defs: Vec<(String, UsageSample)>, refs: Vec<(String, UsageSample)>) {
        if let Some(entries) = self.by_path.remove(path) {
            for (key, pushed) in entries {
                if let Some((count, samples)) = self.refs.get_mut(&key) {
                    samples.retain(|s| s.path != path);
                    *count = count.saturating_sub(pushed);
                    if *count == 0 && samples.is_empty() {
                        self.refs.remove(&key);
                    }
                }
                if let Some(samples) = self.defs.get_mut(&key) {
                    samples.retain(|s| s.path != path);
                    if samples.is_empty() {
                        self.defs.remove(&key);
                    }
                }
            }
        }
        let mut pushed_per_key: HashMap<String, usize> = HashMap::new();
        for (key, sample) in defs {
            if self.defs.len() >= NAV_MAX_KEYS && !self.defs.contains_key(&key) {
                continue;
            }
            let entry = self.defs.entry(key.clone()).or_default();
            if entry.len() < NAV_PER_KEY && !entry.iter().any(|s| s.line_no == sample.line_no && s.path == sample.path) {
                entry.push(sample);
            }
            self.index_name(&key);
            pushed_per_key.entry(key).or_insert(0);
        }
        for (key, sample) in refs {
            if self.refs.len() >= NAV_MAX_KEYS && !self.refs.contains_key(&key) {
                continue;
            }
            let entry = self.refs.entry(key.clone()).or_insert_with(|| (0, Vec::new()));
            entry.0 = entry.0.saturating_add(1);
            if entry.1.len() < NAV_PER_KEY && !entry.1.iter().any(|s| s.line_no == sample.line_no && s.path == sample.path) {
                entry.1.push(sample);
            }
            self.index_name(&key);
            *pushed_per_key.entry(key).or_insert(0) += 1;
        }
        let touched: Vec<(String, usize)> = pushed_per_key.into_iter().collect();
        self.by_path.insert(path.to_string(), touched);
    }

    /// 键的用法总命中数（样例被截断时以计数为准）。
    pub(crate) fn count_of(&self, key: &str) -> usize {
        self.refs.get(key).map(|(n, _)| *n).unwrap_or(0)
    }

    /// 裸名 → 键的反查登记（键的 `#` 后段；无 `#` 取末段短名）。
    fn index_name(&mut self, key: &str) {
        let name = match key.rsplit_once('#') {
            Some((_, name)) => name,
            None => key.rsplit('\\').next().unwrap_or(key),
        };
        let name = name.to_ascii_lowercase();
        if name.is_empty() {
            return;
        }
        let entry = self.by_name.entry(name).or_default();
        if !entry.iter().any(|k| k == key) {
            entry.push(key.to_string());
        }
    }

    /// 按裸名取用法样例（跨键并集，限量——只克隆要用的，不整表复制）。
    pub(crate) fn samples_for_name(&self, name: &str, limit: usize) -> Vec<UsageSample> {
        let Some(keys) = self.by_name.get(&name.to_ascii_lowercase()) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        'keys: for key in keys {
            if let Some((_, samples)) = self.refs.get(key) {
                for sample in samples {
                    out.push(sample.clone());
                    if out.len() >= limit {
                        break 'keys;
                    }
                }
            }
        }
        out
    }

    /// 按裸名的用法总命中数（`N 处用法` 镜片用）。
    /// 图里有数据用图（新），没有再回退持久化计数（实例重建后的兜底）。
    pub(crate) fn count_for_name(&self, name: &str) -> usize {
        let lower = name.to_ascii_lowercase();
        let live = self
            .by_name
            .get(&lower)
            .map(|keys| keys.iter().map(|k| self.count_of(k)).sum())
            .unwrap_or(0);
        if live > 0 {
            return live;
        }
        self.persisted.get(&lower).copied().unwrap_or(0)
    }

    /// 注入持久化计数（activate 恢复）。
    pub(crate) fn seed_persisted(&mut self, counts: HashMap<String, usize>) {
        self.persisted = counts;
    }

    /// 导出（裸名, 计数），供 storage 持久化。
    pub(crate) fn export_counts(&self) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = Vec::new();
        for name in self.by_name.keys() {
            let live = self
                .by_name
                .get(name)
                .map(|keys| keys.iter().map(|k| self.count_of(k)).sum())
                .unwrap_or(0);
            if live > 0 {
                out.push((name.clone(), live));
            }
        }
        out.sort();
        out.truncate(5000);
        out
    }

    /// 某文件的定义锚点（键, 样例）：镜片与装订线动作的落位依据。
    pub(crate) fn defs_for_path(&self, path: &str) -> Vec<(String, UsageSample)> {
        let mut out = Vec::new();
        for (key, samples) in &self.defs {
            for sample in samples.iter().filter(|s| s.path == path) {
                out.push((key.clone(), sample.clone()));
            }
        }
        out
    }

    /// 收录索引期预渲染的定义卡（同文件换血：先撤旧卡再写入）。
    pub(crate) fn record_cards(&mut self, path: &str, cards: Vec<(String, String)>) {
        self.def_cards.retain(|_, (owner, _)| owner != path);
        for (key, card) in cards {
            if self.def_cards.len() >= 2048 {
                break;
            }
            self.def_cards.insert(key, (path.to_string(), card));
        }
    }

    /// 按候选键取预渲染定义卡（第一个命中即用）。
    pub(crate) fn card_for_keys(&self, keys: &[String]) -> Option<String> {
        keys.iter().find_map(|k| self.def_cards.get(k).map(|(_, card)| card.clone()))
    }

    /// 唯一后缀命中（`#method`）才返回：跨命名空间短名拼键错位时的补刀，歧义宁缺。
    pub(crate) fn card_by_unique_suffix(&self, suffix: &str) -> Option<String> {
        let mut found = None;
        for (key, (_, card)) in &self.def_cards {
            if key.ends_with(suffix) {
                if found.is_some() {
                    return None;
                }
                found = Some(card.clone());
            }
        }
        found
    }

    /// 全部定义的（键, 首个样例）：搜索面板按名过滤用。
    pub(crate) fn defs_all(&self) -> Vec<(String, UsageSample)> {
        self.defs
            .iter()
            .filter_map(|(key, samples)| samples.first().map(|s| (key.clone(), s.clone())))
            .collect()
    }
}

/// 注解类常见落点（旧全量索引同一套 glob + 现代 `Attribute/` 目录）：
/// 只做「项目是否在用注解」的存在性探测，不建索引。
const ANNOTATION_GLOBS: [&str; 6] = [
    "**/Annotation/*.php",
    "**/Annotation/**/*.php",
    "**/*Annotation*.php",
    "**/*Attribute*.php",
    "**/Attribute/*.php",
    "**/Attributes/*.php",
];

/// 项目里的一个类：FQN、定义位置、docblock 摘要、是否注解类。
#[derive(Clone)]
pub struct ClassInfo {
    pub fqn: String,
    pub path: String,
    pub range: openidea_plugin::Range,
    pub doc: String,
    pub is_annotation: bool,
}

/// 这个引用是否允许唯一短名兜底：**只有非限定且未导入**的名字可以。
/// 任何 `\`（含前导 `\` 的全局限定名）或已 `use` 导入的别名都算显式引用，
/// 必须精确命中 FQN——绝不把 `@\Vendor\Route` / `@\Route` 改写/跳转到
/// 同短名的无关类。
pub(crate) fn short_fallback_allowed(raw: &str, file: &crate::parse::php_scan::PhpScan) -> bool {
    if raw.contains('\\') {
        return false;
    }
    !file.imports.iter().any(|im| im.alias.eq_ignore_ascii_case(raw.trim()))
}

/// 文本指纹（FNV-1a 64）：文档缓存键的一部分，文本一变（哪怕同字节数）必变。
fn text_fingerprint(text: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for &b in text.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

impl ChinesePhpDocument {
    /// 取文档的扫描结果（带缓存）：文档版本与文本指纹都相同才复用。
    /// 符号查询（带 30s 前缀缓存）：docblock 里敲 `@` 时每键一次 project.symbols，
    /// 0.5.27 排查实测这是补全路径上最大的 RPC 浪费。
    pub(crate) fn symbols_cached(
        &self,
        project: &openidea_plugin::host::Project,
        query: &str,
        limit: u32,
    ) -> Vec<openidea_plugin::SymbolInfo> {
        let key = format!("{limit}\u{1}{}", query.to_ascii_lowercase());
        if let Some((at, hits)) = self.symbols_cache.borrow().get(&key)
            && at.elapsed() <= std::time::Duration::from_secs(30)
        {
            return hits.clone();
        }
        let hits = project.symbols(query, limit).unwrap_or_default();
        let mut cache = self.symbols_cache.borrow_mut();
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(key, (std::time::Instant::now(), hits.clone()));
        hits
    }

    pub(crate) fn mark_hot(&self, path: &str) {
        let mut hot = self.hot_files.borrow_mut();
        if hot.len() >= 256 {
            hot.clear();
        }
        hot.insert(path.to_string());
    }

    /// 解析缓存主入口：一次指纹 + 一次扫描 + 一次分词，两个 Rc 共享。
    fn cached_parse(
        &self,
        doc: &openidea_plugin::hover::Document,
    ) -> (Rc<crate::parse::php_scan::PhpScan>, Rc<Vec<crate::parse::call::Token>>) {
        use std::ops::Deref;
        let fingerprint = text_fingerprint(&doc.text);
        {
            let cache = self.parse_cache.borrow();
            if let Some((path, version, fp, scan, tokens)) = cache.deref()
                && path == &doc.path
                && *version == doc.version
                && *fp == fingerprint
            {
                return (scan.clone(), tokens.clone());
            }
        }
        let scan = Rc::new(crate::parse::php_scan::scan(&doc.text));
        let tokens = Rc::new(crate::parse::call::tokenize(&doc.text));
        *self.parse_cache.borrow_mut() =
            Some((doc.path.clone(), doc.version, fingerprint, scan.clone(), tokens.clone()));
        (scan, tokens)
    }

    pub(crate) fn cached_scan(&self, doc: &openidea_plugin::hover::Document) -> Rc<crate::parse::php_scan::PhpScan> {
        self.mark_hot(&doc.path);
        self.cached_parse(doc).0
    }

    /// 取文档的分词结果（带缓存）：文档版本与文本指纹都相同才复用。
    pub(crate) fn cached_tokens(&self, doc: &openidea_plugin::hover::Document) -> Rc<Vec<crate::parse::call::Token>> {
        self.cached_parse(doc).1
    }

    /// 项目符号是否标记弃用（`@deprecated` docblock 或 `#[\Deprecated]` 属性）。
    /// 方法调用只认与接收者类一致的命中，裸调用只认函数；结果带 TTL 缓存。
    pub(crate) fn userland_deprecated(
        &self,
        doc_path: &str,
        name: &str,
        preferred: Option<&str>,
    ) -> Option<String> {
        use std::ops::Deref;
        let key = format!("{}\u{1}{}", preferred.unwrap_or_default().to_ascii_lowercase(), name.to_ascii_lowercase());
        {
            let cache = self.deprecated_cache.borrow();
            if let Some((at, value)) = cache.deref().get(&key)
                && at.elapsed() <= CACHE_TTL
            {
                return value.clone();
            }
        }
        // 编辑路径零远程（0.5.19 p95 88.9ms 全在宿主 RPC 上）：冷缓存入队后台补。
        self.queue_warm(WarmJob::Deprecated {
            doc_path: doc_path.to_string(),
            name: name.to_string(),
            preferred: preferred.map(str::to_string),
        });
        None
    }

    /// 远程解析弃用标记并写缓存（仅后台预热调用；带窗口限次）。
    pub(crate) fn userland_deprecated_remote(
        &self,
        doc_path: &str,
        name: &str,
        preferred: Option<&str>,
    ) -> Option<String> {
        let key = format!("{}\u{1}{}", preferred.unwrap_or_default().to_ascii_lowercase(), name.to_ascii_lowercase());
        let (since, used) = match self.deprecated_budget.get() {
            Some((since, used)) if since.elapsed() <= CACHE_TTL => (since, used),
            _ => (std::time::Instant::now(), 0),
        };
        if used >= crate::content::usages::SEARCH_BUDGET {
            return None;
        }
        self.deprecated_budget.set(Some((since, used + 1)));
        let chosen = source::find_hits(doc_path, name, preferred, "php").into_iter().find(|hit| {
            match preferred {
                Some(preferred) => hit
                    .container
                    .as_deref()
                    .is_some_and(|c| crate::parse::receiver::short_name(c).eq_ignore_ascii_case(preferred)),
                None => hit.container.is_none(),
            }
        });
        let value = chosen.and_then(|hit| hit.definition.deprecated);
        let mut cache = self.deprecated_cache.borrow_mut();
        if cache.len() >= 512 { cache.clear(); }
        cache.insert(key, (std::time::Instant::now(), value.clone()));
        value
    }

    /// 项目内调用样例卡片段（带 TTL 缓存）：同一符号不重复全文搜索。
    pub(crate) fn usages_cached(&self, doc_path: &str, name: &str) -> Option<String> {
        use std::ops::Deref;
        // 1) 图优先：DocumentIndexer 回填的反向图，零远程、即时首屏。
        let rows = self.nav_usages(doc_path, name);
        if !rows.is_empty() {
            return crate::content::usages::format_usages_block(&rows);
        }
        let key = name.to_ascii_lowercase();
        // 2) 后台预热好的全文搜索缓存。
        {
            let cache = self.usage_cache.borrow();
            if let Some((at, value)) = cache.deref().get(&key)
                && at.elapsed() <= CACHE_TTL
            {
                return value.clone();
            }
        }
        // 3) 不就地 search_text（大项目秒级、必打爆编辑预算）——入队后台预热，本次先不出。
        self.queue_warm(WarmJob::Usages {
            doc_path: doc_path.to_string(),
            name: name.to_string(),
        });
        None
    }

    /// 项目符号的结构化定义（带 TTL 缓存）：签名帮助与行内提示**逐键触发**，
    /// 不缓存就每次按键都走「查符号 → 读文件 → 全文抽定义」（0.5.10 慢报告）。
    pub(crate) fn definition_cached(
        &self,
        doc_path: &str,
        name: &str,
        preferred: Option<&str>,
    ) -> Option<crate::parse::source_docs::Definition> {
        use std::ops::Deref;
        let key = format!(
            "{}\u{1}{}\u{1}{}",
            doc_path,
            preferred.unwrap_or_default().to_ascii_lowercase(),
            name.to_ascii_lowercase()
        );
        {
            let cache = self.definition_cache.borrow();
            if let Some((at, value)) = cache.deref().get(&key)
                && at.elapsed() <= CACHE_TTL
            {
                return value.clone();
            }
        }
        // 编辑路径零远程：冷缓存入队后台补，本次不出项目信息。
        self.queue_warm(WarmJob::Definition {
            doc_path: doc_path.to_string(),
            name: name.to_string(),
            preferred: preferred.map(str::to_string),
        });
        None
    }

    /// 远程解析结构化定义并写缓存（仅后台预热调用）。
    pub(crate) fn definition_remote(
        &self,
        doc_path: &str,
        name: &str,
        preferred: Option<&str>,
    ) -> Option<crate::parse::source_docs::Definition> {
        let key = format!(
            "{}\u{1}{}\u{1}{}",
            doc_path,
            preferred.unwrap_or_default().to_ascii_lowercase(),
            name.to_ascii_lowercase()
        );
        let value = source::find_definition(doc_path, name, preferred, "php");
        let mut cache = self.definition_cache.borrow_mut();
        if cache.len() >= 512 { cache.clear(); }
        cache.insert(key, (std::time::Instant::now(), value.clone()));
        value
    }

    /// 项目里的类/注解类解析（带 TTL 缓存）：项目符号索引定位 + 单文件扫描。
    /// `expected_fqn` 给定时先按全限定名精确匹配。唯一短名兜底**只**在
    /// `short_fallback`（非限定且未导入的引用）时启用，且只指向注解类
    /// （`@Annotation`/`#[Attribute]`，旧索引 `find()` 的真实范围）——
    /// 显式限定引用绝不改写/跳转到无关类（0.5.15 审核 P2：
    /// `@\Vendor\Route` 不得落到 `Local\Route`）。
    pub(crate) fn class_info_cached(
        &self,
        doc_path: &str,
        name: &str,
        expected_fqn: Option<&str>,
        short_fallback: bool,
    ) -> Option<ClassInfo> {
        let list = self.class_infos_cached(doc_path, name);
        let want = expected_fqn.map(|fqn| fqn.trim_start_matches('\\'));
        let sole_annotation = match list.as_slice() {
            [only] if short_fallback && only.is_annotation => Some(only),
            _ => None,
        };
        let chosen = want
            .and_then(|want| list.iter().find(|c| c.fqn.trim_start_matches('\\').eq_ignore_ascii_case(want)))
            .or(sole_annotation)
            .cloned();
        if let Some(info) = &chosen
            && info.is_annotation {
                let mut seen = self.seen_annotations.borrow_mut();
                if seen.len() >= 512 { seen.clear(); }
                seen.insert(info.fqn.to_ascii_lowercase());
            }
        chosen
    }

    /// 同名类候选列表（带 TTL 缓存）：补全要全部候选，定义/快修按 FQN 挑一个。
    pub(crate) fn class_infos_cached(&self, doc_path: &str, name: &str) -> Vec<ClassInfo> {
        use std::ops::Deref;
        let key = format!("{doc_path}\u{1}{}", name.to_ascii_lowercase());
        {
            let cache = self.class_cache.borrow();
            if let Some((at, value)) = cache.deref().get(&key)
                && at.elapsed() <= CACHE_TTL
            {
                return value.clone();
            }
        }
        // 编辑路径零远程：冷缓存入队后台补。
        self.queue_warm(WarmJob::Classes {
            doc_path: doc_path.to_string(),
            name: name.to_string(),
        });
        Vec::new()
    }

    /// 远程解析类候选并写缓存（仅后台预热调用）。
    pub(crate) fn class_infos_remote(&self, doc_path: &str, name: &str) -> Vec<ClassInfo> {
        let key = format!("{doc_path}\u{1}{}", name.to_ascii_lowercase());
        let value = self.resolve_classes(doc_path, name);
        let mut cache = self.class_cache.borrow_mut();
        if cache.len() >= 512 { cache.clear(); }
        cache.insert(key, (std::time::Instant::now(), value.clone()));
        value
    }

    /// 按需解析一次：符号索引挑同名类声明 → 读文件抽 FQN/注解标记/docblock。
    /// 同一 (FQN, 路径) 的重复符号条目（索引重建期可能出现）按一个候选算。
    fn resolve_classes(&self, doc_path: &str, name: &str) -> Vec<ClassInfo> {
        let mut out = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let Ok(projects) = host::projects() else { return out };
        let Some(project) = source::locate_project(&projects, doc_path) else { return out };
        let root = project.root().unwrap_or_default();
        let Ok(symbols) = project.symbols(name, 8) else { return out };
        for hit in symbols.iter().filter(|s| {
            s.name.eq_ignore_ascii_case(name)
                && matches!(s.kind.as_str(), "class" | "interface" | "trait" | "enum")
        }) {
            if out.len() >= 8 { break; }
            let relative = hit.location.path.strip_prefix(&root).unwrap_or(&hit.location.path);
            let relative = relative.trim_start_matches(['/', '\\']);
            let Ok(text) = project.read_file(relative) else { continue };
            let scan = crate::parse::php_scan::scan(&text);
            let Some(class) = scan.classes.iter().find(|c| c.name.eq_ignore_ascii_case(name)) else { continue };
            let fqn = match scan.namespace.as_deref().filter(|ns| !ns.is_empty()) {
                Some(ns) => format!("{ns}\\{}", class.name),
                None => class.name.clone(),
            };
            if !seen.insert((fqn.to_ascii_lowercase(), hit.location.path.clone())) {
                continue;
            }
            let doc = crate::parse::source_docs::extract_definition_for(&text, name, "php")
                .and_then(|d| d.doc)
                .map(|d| d.summary)
                .unwrap_or_default();
            out.push(ClassInfo {
                fqn,
                path: hit.location.path.clone(),
                range: byte_range(&text, class.name_at, class.name_at + class.name.len()),
                doc,
                is_annotation: class.is_annotation,
            });
        }
        out
    }

    /// 项目是否在用注解（旧索引 `is_empty()` 的等价判定）：任一 glob 命中的文件里
    /// 真有 `@Annotation`/`#[Attribute]` 类即真。TTL 缓存——不用注解的项目不刷注解警告。
    pub(crate) fn project_uses_annotations(&self, doc_path: &str) -> bool {
        use std::ops::Deref;
        let Ok(projects) = host::projects() else { return false };
        let Some(project) = source::locate_project(&projects, doc_path) else { return false };
        let root = project.root().unwrap_or_default();
        {
            let cache = self.annotation_probe.borrow();
            if let Some((at, value)) = cache.deref().get(&root)
                && at.elapsed() <= CACHE_TTL
            {
                return *value;
            }
        }
        let mut found = false;
        let mut reads = 0u32;
        'probe: for glob in ANNOTATION_GLOBS {
            let Ok(paths) = project.find_files(glob, 8) else { continue };
            for path in &paths {
                if reads >= 12 { break 'probe; }
                if path.contains("/node_modules/") { continue; }
                let relative = path.strip_prefix(&root).unwrap_or(path);
                let relative = relative.trim_start_matches(['/', '\\']);
                let Ok(text) = project.read_file(relative) else { continue };
                reads += 1;
                let scan = crate::parse::php_scan::scan(&text);
                if scan.classes.iter().any(|c| c.is_annotation) {
                    found = true;
                    break 'probe;
                }
            }
        }
        let mut cache = self.annotation_probe.borrow_mut();
        if cache.len() >= 64 { cache.clear(); }
        cache.insert(root, (std::time::Instant::now(), found));
        found
    }

    /// 「隐藏系统悬浮」开关值（带缓存）。
    pub(crate) fn hide_lsp(&self) -> bool {
        if let Some(cached) = self.hide_lsp.get() { return cached; }
        let value = host::setting_bool(SETTING_HIDE_LSP).unwrap_or(false);
        self.hide_lsp.set(Some(value));
        value
    }

    /// 源码悬浮（带缓存）。
    pub(crate) fn source_hover_cached(&self, doc_path: &str, name: &str, preferred: Option<&str>, language: &str) -> Option<String> {
        let key = format!("{name}\u{1}{}\u{1}{language}", preferred.unwrap_or_default());
        if let Some(cached) = self.source_cache.borrow().get(&key) { return cached.clone(); }
        // 编辑路径零远程：冷缓存入队后台补（定义任务同批补源码卡）。
        self.queue_warm(WarmJob::Definition {
            doc_path: doc_path.to_string(),
            name: name.to_string(),
            preferred: preferred.map(str::to_string),
        });
        None
    }

    /// 远程构建源码卡并写缓存（仅后台预热调用）。
    pub(crate) fn source_hover_remote(
        &self,
        doc_path: &str,
        name: &str,
        preferred: Option<&str>,
        language: &str,
    ) -> Option<String> {
        let key = format!("{name}\u{1}{}\u{1}{language}", preferred.unwrap_or_default());
        let value = source::source_hover(doc_path, name, preferred, language);
        let mut cache = self.source_cache.borrow_mut();
        if cache.len() >= 512 { cache.clear(); }
        cache.insert(key, value.clone());
        value
    }

    /// 源码卡片入口：词法分析给出的调用/词位 → 卡片（含项目内用法样例）。
    pub(crate) fn hover_to(&self, doc: &openidea_plugin::hover::Document, word: &call::Call, language: &str) -> Option<openidea_plugin::hover::Hover> {
        // 冷数据静默降级（下一悬停补全）：占位符两次用户测试均判噪声，撤除。
        let card = self.source_card(doc, word, language)?;
        let card = match self.usages_cached(&doc.path, &word.name) {
            Some(usages) => format!("{card}\n\n{usages}"),
            None => card,
        };


        let card = fit_markdown(card);
        Some(openidea_plugin::hover::Hover::new(card).range(openidea_plugin::Range {
            start: openidea_plugin::text::position(&doc.text, word.start),
            end: openidea_plugin::text::position(&doc.text, word.end),
        }))
    }
}

impl ChinesePhpDocument {
    /// 预热入队（编辑路径冷缓存时）；同 (任务, 名字) 去重、限量 32。
    pub(crate) fn queue_warm(&self, job: WarmJob) {
        let name = match &job {
            WarmJob::Usages { name, .. }
            | WarmJob::Definition { name, .. }
            | WarmJob::Deprecated { name, .. }
            | WarmJob::Classes { name, .. } => name.as_str(),
        };
        if name.is_empty() || name.len() > 128 {
            return;
        }
        let mut queue = self.pending_warm.borrow_mut();
        if queue.contains(&job) {
            return;
        }
        if queue.len() >= 32 {
            queue.remove(0);
        }
        queue.push(job);
    }

    /// 后台消化预热队列：远程解析并写缓存（事件回调里跑，带任务壳、可取消）。
    /// 编辑路径的项目查询全部走这里——`project.symbols`/`read_file`/`search_text`
    /// 在大项目上 30~500ms 级，绝不能出现在 hover/诊断/补全的调用里（0.5.19 实测）。
    /// 事件触发的预热（带 30s 冷却：大项目上不能每开一个文件就跑全量预热）。
    pub(crate) fn warm_pending(&mut self) {
        if let Some(last) = self.last_warm.get()
            && last.elapsed() < std::time::Duration::from_secs(60)
            && self.pending_warm.borrow().len() < 8
        {
            return;
        }
        self.last_warm.set(Some(std::time::Instant::now()));
        self.warm_pending_now();
    }

    /// 光标停稳触发的快暖：小队列直接跑（LIFO，悬停对象优先）、不起状态栏任务、
    /// 3 秒微冷却——把「稍后重新悬停」的窗口压到接近零（0.5.26 优化核心）。
    pub(crate) fn warm_quick(&mut self) {
        if self.pending_warm.borrow().is_empty() {
            return;
        }
        if let Some(last) = self.last_quick.get()
            && last.elapsed() < std::time::Duration::from_secs(3)
        {
            return;
        }
        self.last_quick.set(Some(std::time::Instant::now()));
        let jobs: Vec<WarmJob> = {
            let mut queue = self.pending_warm.borrow_mut();
            // 事件处理器只有 5s 预算：最多暖 2 个、跳过最慢的全文搜索类
            //（留在队里交给批量通道）——快暖不得自伤事件投递。
            let mut picked = Vec::new();
            while picked.len() < 2 {
                match queue.last() {
                    Some(WarmJob::Usages { .. }) | None => break,
                    Some(_) => picked.push(queue.pop().expect("checked")),
                }
            }
            picked // 已是 LIFO：最近入队（悬停对象）在前
        };
        for job in jobs {
            match job {
                WarmJob::Usages { doc_path, name } => {
                    let key = name.to_ascii_lowercase();
                    if self.usage_cache.borrow().contains_key(&key) {
                        continue;
                    }
                    let value = crate::content::usages::usages_block(&doc_path, &name);
                    let mut cache = self.usage_cache.borrow_mut();
                    if cache.len() >= 512 {
                        cache.clear();
                    }
                    cache.insert(key, (std::time::Instant::now(), value));
                }
                WarmJob::Definition { doc_path, name, preferred } => {
                    self.definition_remote(&doc_path, &name, preferred.as_deref());
                    self.source_hover_remote(&doc_path, &name, preferred.as_deref(), "php");
                }
                WarmJob::Deprecated { doc_path, name, preferred } => {
                    self.userland_deprecated_remote(&doc_path, &name, preferred.as_deref());
                }
                WarmJob::Classes { doc_path, name } => {
                    self.class_infos_remote(&doc_path, &name);
                }
            }
        }
    }

    /// 立即预热（无冷却）：显式调用与后台通道用。
    pub(crate) fn warm_pending_now(&mut self) {
        let jobs: Vec<WarmJob> = {
            let mut queue = self.pending_warm.borrow_mut();
            std::mem::take(&mut *queue)
        };
        if jobs.is_empty() {
            return;
        }
        // 热文件优先（用户眼前的卡片先补上）。
        let hot = self.hot_files.borrow().clone();
        let mut jobs = jobs;
        jobs.sort_by_key(|job| {
            let path = match job {
                WarmJob::Usages { doc_path, .. }
                | WarmJob::Definition { doc_path, .. }
                | WarmJob::Deprecated { doc_path, .. }
                | WarmJob::Classes { doc_path, .. } => doc_path.as_str(),
            };
            !hot.contains(path)
        });
        let task = host::begin_task("PHP 文档：预热项目解析", true);
        for (done, job) in jobs.iter().enumerate() {
            if task.is_cancelled() {
                break;
            }
            let label = match job {
                WarmJob::Usages { name, .. }
                | WarmJob::Definition { name, .. }
                | WarmJob::Deprecated { name, .. }
                | WarmJob::Classes { name, .. } => name.as_str(),
            };
            task.report(done as u32, Some(jobs.len() as u32), Some(label));
            match job {
                WarmJob::Usages { doc_path, name } => {
                    let key = name.to_ascii_lowercase();
                    if self.usage_cache.borrow().contains_key(&key) {
                        continue;
                    }
                    let value = crate::content::usages::usages_block(doc_path, name);
                    let mut cache = self.usage_cache.borrow_mut();
                    if cache.len() >= 512 {
                        cache.clear();
                    }
                    cache.insert(key, (std::time::Instant::now(), value));
                }
                WarmJob::Definition { doc_path, name, preferred } => {
                    self.definition_remote(doc_path, name, preferred.as_deref());
                    self.source_hover_remote(doc_path, name, preferred.as_deref(), "php");
                }
                WarmJob::Deprecated { doc_path, name, preferred } => {
                    self.userland_deprecated_remote(doc_path, name, preferred.as_deref());
                }
                WarmJob::Classes { doc_path, name } => {
                    self.class_infos_remote(doc_path, name);
                }
            }
        }
        save_nav_counts(&self.nav.borrow().export_counts());
    }

    /// `DocumentIndexer` 回填：按文件换血进反向图。
    pub(crate) fn record_nav(
        &self,
        path: &str,
        defs: Vec<(String, UsageSample)>,
        refs: Vec<(String, UsageSample)>,
    ) {
        self.nav.borrow_mut().record(path, defs, refs);
    }

    /// 图优先的用法样例（转成卡片行结构；相对路径按项目根算）。
    pub(crate) fn nav_usages(&self, doc_path: &str, name: &str) -> Vec<crate::content::usages::Usage> {
        let samples = self.nav.borrow().samples_for_name(name, crate::content::usages::MAX_SAMPLES);
        if samples.is_empty() {
            return Vec::new();
        }
        let projects = host::projects().unwrap_or_default();
        let root = crate::content::source::locate_project(&projects, doc_path)
            .and_then(|project| project.root().ok())
            .unwrap_or_default();
        samples
            .into_iter()
            .take(crate::content::usages::MAX_SAMPLES)
            .map(|s| {
                let relative = s
                    .path
                    .strip_prefix(&root)
                    .unwrap_or(&s.path)
                    .trim_start_matches(['/', '\\'])
                    .to_string();
                crate::content::usages::Usage { relative, absolute: s.path, line_no: s.line_no, line: s.line }
            })
            .collect()
    }
}

impl Plugin for ChinesePhpDocument {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        host::subscribe(EventKind::SettingsChanged)?;
        // 用法预热的触发面：编辑落盘/文件集变化/切换编辑器时消化队列（后台任务，不占编辑窗）。
        // 千万别裸订阅 document-changed：SDK 侧恒拒（"document-changed is delivered only
        // for paths named with subscribe-paths"），subscribe_paths 点名它还要 editor.read
        // 能力——预热不值得多要能力，用 EditorFocused 顶上即可（0.5.19 激活失败教训）。
        host::subscribe(EventKind::FileSaved)?;
        host::subscribe(EventKind::FilesChanged)?;
        host::subscribe(EventKind::CaretMoved)?;
        let _ = host::subscribe_paths("file-saved", &["**/*.php"]);
        // 实例重建后恢复用法计数（只影响展示；行样例由重索引/预热自愈）。
        self.nav.borrow_mut().seed_persisted(load_nav_counts());
        // 首次激活轻量引导：把藏着的三件套点一下名（实例一次；storage 可用则跨实例只弹一次）。
        if !self.welcome_shown.get() && host::storage::get("welcome-v0").ok().flatten().is_none() {
            self.welcome_shown.set(true);
            let _ = host::storage::set("welcome-v0", "1");
            host::notify(
                NotificationLevel::Info,
                "PHP 中文助手",
                "已就绪：内置函数中文文档悬浮；「N 处用法」镜片可点开用法页；命令面板搜「PHP 中文文档」查内置与项目符号。",
            );
        }
        sync_all(None);
        set_coverage_status();
        Ok(())
    }

    fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        let mut warm = false;
        for event in events {
            match event {
                Event::Other { kind, .. } if kind == "settings-changed" => {
                    self.hide_lsp.set(None);
                    self.source_cache.borrow_mut().clear();
                    self.parse_cache.borrow_mut().take();
                    sync_all(Some(ctx));
                }
                Event::FileSaved(_) | Event::FilesChanged(_) => warm = true,
                Event::Other { kind, data } if kind == "caret-moved" => {
                    // 光标停稳即快暖（悬停前必有停顿）；`settled` 在 JSON 里标记。
                    if data.contains("\"settled\":true") || data.contains("\"settled\": true") {
                        self.warm_quick();
                    }
                }
                Event::WatchedFilesChanged(_) => {
                    // 被监视的类定义文件变了：解析缓存整体失效（定义/源卡/类解析）。
                    self.definition_cache.borrow_mut().clear();
                    self.source_cache.borrow_mut().clear();
                    self.class_cache.borrow_mut().clear();
                }
                _ => {}
            }
        }
        // 队列为空时是空操作；有积压才起后台任务跑全文搜索（#11002：绝不占编辑窗）。
        if warm {
            self.warm_pending();
        }
    }

    fn run_command(&mut self, id: &str, ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        match id {
            "reindex" => {
                let editor = ctx.editor().ok_or_else(|| Error::Failed("请先打开一个 PHP 文件".into()))?;
                let path = editor.path();
                if host::project_of(&path).is_none() {
                    return Err(Error::Failed("文件不在项目中".into()));
                }
                self.class_cache.borrow_mut().clear();
                self.seen_annotations.borrow_mut().clear();
                self.definition_cache.borrow_mut().clear();
                self.source_cache.borrow_mut().clear();
                let message = "已清理解析缓存（注解/类信息按需从项目索引重建）".to_string();
                host::notify(NotificationLevel::Info, "PHP 中文文档", &message);
                Ok(Some(message))
            }
            "show-doc" => {
                let name = arg.unwrap_or_default().to_string();
                let card = builtin_doc_markdown(&name).ok_or_else(|| Error::NotFound(name.clone()))?;
                open_card_tab(&format!("doc-{name}"), &format!("PHP 文档：{name}"), &card)?;
                Ok(Some(card))
            }
            "show-usages" => {
                let name = arg.unwrap_or_default().to_string();
                let doc_path = ctx.editor().map(|editor| editor.path()).unwrap_or_default();
                let rows = self.nav_usages(&doc_path, &name);
                let body = crate::content::usages::format_usages_block(&rows)
                    .unwrap_or_else(|| format!("### 项目内用法\n\n暂无 `{name}` 的调用样例（图索引未覆盖或确实无人调用）。"));
                open_card_tab(&format!("usages-{name}"), &format!("用法：{name}"), &body)?;
                Ok(Some(body))
            }
            other => Err(Error::NotFound(other.into())),
        }
    }
}

/// storage 键与格式版本：`v1 <generation>\n<name>\t<count>`。
const NAV_COUNTS_KEY: &str = "nav-counts";

/// 当前项目的索引代数（缓存键的一部分；项目重建后丢弃旧持久化数据）。
fn project_generation_tag() -> u64 {
    host::projects()
        .ok()
        .and_then(|projects| projects.into_iter().next())
        .and_then(|project| project.generation().ok())
        .unwrap_or(0)
}

/// 把用法计数写入持久化存储（轻量：只存计数，行文本样例由重索引自愈）。
fn save_nav_counts(counts: &[(String, usize)]) {
    let mut body = format!("v1 {}\n", project_generation_tag());
    for (name, count) in counts {
        body.push_str(&format!("{name}\t{count}\n"));
    }
    let _ = host::storage::set(NAV_COUNTS_KEY, &body);
}

/// 读取持久化计数；代数不符或格式不对则丢弃。
fn load_nav_counts() -> std::collections::HashMap<String, usize> {
    let Ok(Some(body)) = host::storage::get(NAV_COUNTS_KEY) else {
        return std::collections::HashMap::new();
    };
    let mut lines = body.lines();
    let Some(header) = lines.next() else {
        return std::collections::HashMap::new();
    };
    let Some(tag) = header.strip_prefix("v1 ") else {
        return std::collections::HashMap::new();
    };
    if tag.trim().parse::<u64>().ok() != Some(project_generation_tag()) {
        return std::collections::HashMap::new();
    }
    let mut out = std::collections::HashMap::new();
    for line in lines {
        if let Some((name, count)) = line.split_once('\t')
            && !name.is_empty()
            && let Ok(count) = count.parse::<usize>()
        {
            out.insert(name.to_ascii_lowercase(), count);
        }
    }
    out
}

/// 打开内容页（卡片 markdown）。
fn open_card_tab(key: &str, title: &str, markdown: &str) -> Result<(), Error> {
    host::open_content_tab(&openidea_plugin::ContentTab {
        key: key.to_string(),
        title: title.to_string(),
        file_name: Some(format!("{title}.md")),
        language: Some("markdown".into()),
        content: markdown.to_string(),
        read_only: true,
        actions: Vec::new(),
    })
}

/// 内置函数的中文文档卡（`show-doc` / 搜索结果用）。
fn builtin_doc_markdown(name: &str) -> Option<String> {
    let zh = crate::content::docs::document_for(name);
    let en = crate::content::docs::original_for(name);
    crate::content::docs::pick_content(name, zh, en, true, crate::content::docs::is_builtin(name), None)
}

/// 写入项目设置并引导用户重开项目。
fn sync_project(project: &Project, hide: bool) {
    let current = project.read_file(SETTINGS_PATH).unwrap_or_default();
    match settings_sync::apply_hide_lsp(&current, hide) {
        Ok((next, changed)) => {
            if changed {
                match project.write_file(SETTINGS_PATH, &next) {
                    Ok(()) => prompt_reload(project, hide),
                    Err(error) => host::notify(NotificationLevel::Warning, "PHP 中文文档",
                        &format!("写入项目设置失败：{error}")),
                }
            }
        }
        Err(message) => host::notify(NotificationLevel::Warning, "PHP 中文文档", &message),
    }
}

/// 重启引导文案：写入设置后必须重开项目/重启 IDE 才生效。
fn reload_prompt(hide: bool) -> String {
    let action = if hide {
        "已隐藏 PHP 语言服务器的悬浮，只显示中文文档与源码卡片"
    } else {
        "已恢复 PHP 语言服务器的原生悬浮"
    };
    format!("{action}。重新打开项目或重启 OpenIDEA 后生效。")
}

/// 弹确认框引导用户重新打开项目（等效重启当前项目窗口）。
fn prompt_reload(project: &Project, hide: bool) {
    let body = format!("{}是否立即重新打开项目？", reload_prompt(hide));
    match host::confirm("需要重新打开项目", &body) {
        Ok(true) => {
            let reopened = project.root().ok()
                .map(|root| host::open_project(&root, false).is_ok())
                .unwrap_or(false);
            if !reopened {
                host::notify(NotificationLevel::Warning, "PHP 中文文档",
                    "未能自动重新打开项目，请手动重开项目或重启 OpenIDEA 使设置生效。");
            }
        }
        Ok(false) => host::notify(NotificationLevel::Info, "PHP 中文文档",
            &format!("{}可在稍后自行重开项目生效。", reload_prompt(hide))),
        Err(_) => host::notify(NotificationLevel::Info, "PHP 中文文档", &reload_prompt(hide)),
    }
}

/// 把当前开关值同步到所有打开的项目。
fn sync_all(ctx: Option<&Invocation>) {
    let hide = host::setting_bool(SETTING_HIDE_LSP).unwrap_or(false);
    let mut synced: Vec<String> = Vec::new();
    if let Some(ctx) = ctx
        && let Some(project) = ctx.project() {
            let root = project.root().unwrap_or_default();
            synced.push(root);
            sync_project(&project, hide);
        }
    if let Ok(projects) = host::projects() {
        for project in projects {
            let root = project.root().unwrap_or_default();
            if synced.contains(&root) { continue; }
            synced.push(root);
            sync_project(&project, hide);
        }
    }
}

/// 状态栏显示内置函数文档翻译覆盖率。
fn set_coverage_status() {
    let total = crate::content::docs::BUILTIN_NAMES.len();
    let translated = crate::content::docs::translated_count();
    let pct = translated.saturating_mul(100).checked_div(total).unwrap_or(0);
    host::set_status_item(
        "php-doc-coverage",
        &StatusItem {
            text: format!("中译 {pct}%"),
            tooltip: Some(format!("PHP 内置函数文档：{translated}/{total} 已翻译为中文")),
            command: None,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reload_prompt_mentions_restart_for_both_states() {
        assert!(reload_prompt(true).contains("隐藏"));
        assert!(reload_prompt(true).contains("重新打开项目或重启"));
        assert!(reload_prompt(false).contains("恢复"));
    }

    #[test]
    fn same_length_edit_invalidates_document_caches() {
        use openidea_plugin::hover::Document;
        let app = ChinesePhpDocument::default();
        // 审核 P2 复现条件：同字节数改写（分号形态 → 花括号形态，去掉尾部 3 字节填充补偿）
        let v1 = Document {
            path: "x.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nnamespace App;\n/** @Route */\nclass Demo {}\n//\n".into(),
        };
        let v2 = Document {
            path: "x.php".into(),
            language: "php".into(),
            version: 2,
            text: "<?php\nnamespace App {\n/** @Route */\nclass Demo {}\n}\n".into(),
        };
        assert_eq!(v1.text.len(), v2.text.len(), "复现条件：两次文本字节数相同");
        let s1 = app.cached_scan(&v1);
        let s2 = app.cached_scan(&v2);
        assert_ne!(s1.import_at, s2.import_at, "扫描缓存必须按文本失效：{:?} vs {:?}", s1.import_at, s2.import_at);
        let t1 = app.cached_tokens(&v1);
        let t2 = app.cached_tokens(&v2);
        assert_ne!(t1, t2, "分词缓存必须按文本失效");
    }

    #[test]
    fn usage_never_searches_inline_and_warms_in_background() {
        use openidea_plugin::TextSearch;
        use openidea_plugin::mock::MockHost;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};
        let mock = MockHost::install();
        let calls = Arc::new(AtomicU32::new(0));
        let count = calls.clone();
        mock.add_project("/project");
        mock.on_search(move |_q, _l| {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(TextSearch::default())
        });
        let mut app = ChinesePhpDocument::default();
        // hover 热路径绝不就地全文搜索（大项目秒级、必打爆编辑预算）——只入队。
        for i in 0..12 {
            assert_eq!(app.usages_cached("/project/a.php", &format!("fn{i}")), None);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0, "hover 热路径不得触发 search_text");
        assert_eq!(app.pending_warm.borrow().len(), 12, "全部入队待预热");
        // 后台预热消化队列，结果进缓存；重查不再触发搜索。
        app.warm_pending_now();
        assert!(calls.load(Ordering::SeqCst) > 0, "预热应触发搜索");
        assert!(app.pending_warm.borrow().is_empty(), "队列应被消化");
        let fired = calls.load(Ordering::SeqCst);
        for i in 0..12 {
            app.usages_cached("/project/a.php", &format!("fn{i}"));
        }
        assert_eq!(calls.load(Ordering::SeqCst), fired, "缓存命中不应触发搜索");
    }

    #[test]
    fn nav_graph_answers_usages_without_remote_calls() {
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install();
        let app = ChinesePhpDocument::default();
        app.record_nav(
            "/project/a.php",
            vec![],
            vec![(
                "helper".to_string(),
                UsageSample { path: "/project/b.php".into(), line_no: 7, line: "helper(1);".into() },
            )],
        );
        let block = app.usages_cached("/project/a.php", "helper").expect("图数据应能回答用法");
        assert!(block.contains("### 项目内用法"), "{block}");
        assert!(block.contains("helper(1);"), "{block}");
        assert_eq!(app.pending_warm.borrow().len(), 0, "图优先命中不应入队");
        drop(mock);
    }

    #[test]
    fn activate_smoke_with_mock_host() {
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install().with_capabilities(&["project.read", "project.write", "events"]);
        let mut app = ChinesePhpDocument::default();
        let ctx = openidea_plugin::Context::default();
        assert!(app.activate(&ctx).is_ok(), "激活不得失败（订阅集合必须全部合法）");
        drop(mock);
    }

    #[test]
    fn edit_path_never_queries_project_index() {
        // 契约回归（0.5.19 p95 88.9ms 教训）：编辑路径的四个远程入口冷缓存时
        // 只入队、不查符号索引——种下符号后首查必须为空，预热后才命中。
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.add_file(
            "src/Legacy.php",
            "<?php\n/** @deprecated 用 newSend() */\nfunction legacySend() {}\n",
        );
        mock.set_symbols(
            "/project",
            vec![openidea_plugin::SymbolInfo {
                name: "legacySend".into(),
                kind: "function".into(),
                container: None,
                location: openidea_plugin::Location {
                    path: "/project/src/Legacy.php".into(),
                    range: openidea_plugin::Range::new(
                        openidea_plugin::Position::new(2, 0),
                        openidea_plugin::Position::new(2, 10),
                    ),
                },
            }],
        );
        let mut app = ChinesePhpDocument::default();
        // 冷缓存首查：全部空手（绝不触发 project.symbols / find_hits / read_file）
        assert!(app.definition_cached("/project/use.php", "legacySend", None).is_none());
        assert!(app.userland_deprecated("/project/use.php", "legacySend", None).is_none());
        assert!(app.class_infos_cached("/project/use.php", "legacySend").is_empty());
        assert!(app.source_hover_cached("/project/use.php", "legacySend", None, "php").is_none());
        assert_eq!(app.pending_warm.borrow().len(), 3, "定义/弃用/类三类任务（定义与源码卡同任务去重）");
        // 预热后命中
        app.warm_pending_now();
        assert!(app.userland_deprecated("/project/use.php", "legacySend", None).is_some(), "预热后应命中弃用标记");
        assert!(app.definition_cached("/project/use.php", "legacySend", None).is_some(), "预热后应命中定义");
        drop(mock);
    }

    #[test]
    fn quick_warm_drains_lifo_without_task_shell() {
        // 光标停稳快暖：LIFO（悬停对象先暖）、每轮最多 2 个、Usages 留给批量通道、
        // 3s 微冷却防刷——事件处理器只有 5s 预算，快暖不得自伤。
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        let mut app = ChinesePhpDocument::default();
        app.queue_warm(WarmJob::Usages { doc_path: "/project/a.php".into(), name: "slow_search".into() });
        app.queue_warm(WarmJob::Definition { doc_path: "/project/a.php".into(), name: "older".into(), preferred: None });
        app.queue_warm(WarmJob::Definition { doc_path: "/project/a.php".into(), name: "newer".into(), preferred: None });
        app.warm_quick();
        // Usages 不动（留给批量），定义类按 LIFO 暖 2 个
        let left: Vec<String> = app
            .pending_warm
            .borrow()
            .iter()
            .map(|j| match j {
                WarmJob::Usages { name, .. }
                | WarmJob::Definition { name, .. }
                | WarmJob::Deprecated { name, .. }
                | WarmJob::Classes { name, .. } => name.clone(),
            })
            .collect();
        assert_eq!(left, vec!["slow_search".to_string()], "Usages 留队、两个定义被暖：{left:?}");
        // 微冷却期内不重复快暖
        app.queue_warm(WarmJob::Definition { doc_path: "/project/a.php".into(), name: "later".into(), preferred: None });
        app.warm_quick();
        assert_eq!(app.pending_warm.borrow().len(), 2, "3s 冷却期内不重复快暖");
        drop(mock);
    }

    #[test]
    fn cold_hover_is_silent_not_placeholder() {
        // 占位符两次用户测试均判噪声：冷悬停静默返回 None（下一悬停补全）。
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        let app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/a.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nmy_helper(1);\n".into(),
        };
        let word = crate::parse::call::Call { name: "my_helper".into(), start: 7, end: 16 };
        assert!(app.hover_to(&doc, &word, "php").is_none(), "冷悬停不得弹占位");
        drop(mock);
    }

    #[test]
    fn warm_respects_cooldown() {
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        let mut app = ChinesePhpDocument::default();
        app.queue_warm(WarmJob::Usages { doc_path: "/project/a.php".into(), name: "f1".into() });
        app.warm_pending();
        assert!(app.last_warm.get().is_some());
        let queued_at = app.last_warm.get();
        // 冷却期内只攒不跑：任务留队、时间戳不推进
        app.queue_warm(WarmJob::Usages { doc_path: "/project/a.php".into(), name: "f2".into() });
        app.warm_pending();
        assert_eq!(app.last_warm.get(), queued_at, "30s 冷却期内不得重复预热");
        assert_eq!(app.pending_warm.borrow().len(), 1, "任务应留在队列里");
        drop(mock);
    }

    #[test]
    fn welcome_notifies_once() {
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install().with_capabilities(&["project.read", "project.write", "events"]);
        let mut app = ChinesePhpDocument::default();
        let ctx = openidea_plugin::Context::default();
        let _ = app.activate(&ctx);
        let first = mock
            .notifications()
            .iter()
            .filter(|n| n.body.contains("N 处用法"))
            .count();
        assert_eq!(first, 1, "首启引导恰一次");
        let _ = app.activate(&ctx);
        let second = mock
            .notifications()
            .iter()
            .filter(|n| n.body.contains("N 处用法"))
            .count();
        assert_eq!(second, 1, "再次激活不再引导");
        drop(mock);
    }

    #[test]
    fn nav_record_replaces_file_entries() {
        let app = ChinesePhpDocument::default();
        let sample = |line: u32| UsageSample { path: "/project/a.php".into(), line_no: line, line: "x();".into() };
        app.record_nav("/project/a.php", vec![], vec![("k".to_string(), sample(1))]);
        assert_eq!(app.nav.borrow().count_for_name("k"), 1);
        app.record_nav("/project/a.php", vec![], vec![("k".to_string(), sample(2)), ("k".to_string(), sample(3))]);
        assert_eq!(app.nav.borrow().count_for_name("k"), 2, "旧文件贡献必须先失效");
        let rows = app.nav.borrow().samples_for_name("k", 24);
        assert!(rows.iter().all(|s| s.line_no != 1), "{rows:?}");
    }
}
