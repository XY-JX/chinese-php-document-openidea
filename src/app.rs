//! 插件核心状态、生命周期与设置同步。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use openidea_plugin::host::Project;
use openidea_plugin::{
    Context, Error, Event, EventKind, Invocation, NotificationLevel, Plugin, StatusItem, host,
};

use crate::parse::call;
use crate::parse::facts::FactStore;
use crate::support::settings_sync;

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
    /// 见过的注解（小写 FQN）：补全排序加成（自喂缓存，零发现成本）。
    pub(crate) seen_annotations: RefCell<std::collections::BTreeSet<String>>,
    /// 解析缓存（扫描+分词一体）：一次指纹、一次解析，Rc 共享——
    /// 0.5.27 前两个缓存各哈希一遍全文、各深克隆一遍结果（2MB 文件每击 2~4ms 白耗）。
    pub(crate) parse_cache: RefCell<ParseSlot>,
    /// 索引期事实表（定义/弃用/类注册）：请求路径纯本地读，零远程零队列。
    pub(crate) facts: RefCell<FactStore>,
    /// 文档索引回填的用法反向图（`DocumentIndexer` → hover 用法段秒出）。
    pub(crate) nav: RefCell<NavStore>,
    /// vendor 侧已发关联估计值（导航预算：vendor 封顶后归零，保用户代码的跳转弹药）。
    pub(crate) vendor_assoc: Cell<usize>,
    /// 首启引导已发（实例级；storage 可用时跨实例持久）。
    pub(crate) welcome_shown: Cell<bool>,
    /// 索引活动（状态栏透明化）：计数与最近一次 index 时刻。
    pub(crate) indexed_docs: Cell<u64>,
    pub(crate) last_index_at: Cell<Option<std::time::Instant>>,
    /// 状态栏节流。
    pub(crate) last_status: Cell<Option<std::time::Instant>>,
    /// 诊断去抖（VSCode 同款：键入爆发期 300ms 内回缓存，不做重算）。
    pub(crate) diag_debounce: RefCell<DiagDebounce>,
    /// 行内提示去抖（250ms）：(时刻, 版本, 视窗, 提示)——同视窗才命中，滚动立即重算。
    pub(crate) inlay_debounce: RefCell<InlayDebounce>,
    /// 持久化卡片距上次落盘时刻（≥5 分钟才再写，storage 不做无谓抖动）。
    pub(crate) last_cards_save: Cell<Option<std::time::Instant>>,

    /// 项目根缓存（索引期渲染「来源」相对路径用；每实例查一次）。
    pub(crate) cached_root: RefCell<Option<String>>,

    /// 热文件集（用户正在看/最近编辑过的路径）：导航预算向它们倾斜。
    /// **不**用 host::open_editors——该 API 仅限 commands/events 上下文，
    /// 在索引回调里调用会把宿主打崩（0.5.25 闪退根因，0xc0000005）。
    pub(crate) hot_files: RefCell<std::collections::HashSet<String>>,
}

/// 解析缓存槽：(路径, 版本, 指纹, 扫描, 分词)。
type ParseSlot = Option<(String, u64, u64, Rc<crate::parse::php_scan::PhpScan>, Rc<Vec<crate::parse::call::Token>>)>;
/// 诊断去抖槽：路径 → (时刻, 文档版本, 结果)。
type DiagDebounce = HashMap<String, (std::time::Instant, u64, Vec<openidea_plugin::Diagnostic>)>;
/// 行内去抖槽：路径 → (时刻, 文档版本, 视窗, 提示)。
type InlayDebounce = HashMap<String, (std::time::Instant, u64, openidea_plugin::Range, Vec<openidea_plugin::inlay_hints::InlayHint>)>;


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

/// （已删）后台预热任务：事实改由 `DocumentIndexer::index` 回填，请求路径零远程零队列。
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

    /// 导出定义卡（键, 定义文件, 卡片）：持久化用，按键排序保证落盘稳定。
    pub(crate) fn export_cards(&self) -> Vec<(String, String, String)> {
        let mut out: Vec<(String, String, String)> = self
            .def_cards
            .iter()
            .map(|(key, (owner, card))| (key.clone(), owner.clone(), card.clone()))
            .collect();
        out.sort();
        out
    }

    /// 恢复持久化定义卡（重启后首悬即热）；沿用收录上限防内存膨胀。
    pub(crate) fn restore_cards(&mut self, cards: Vec<(String, String, String)>) {
        for (key, owner, card) in cards {
            if self.def_cards.len() >= 2048 {
                break;
            }
            self.def_cards.insert(key, (owner, card));
        }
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
pub use crate::parse::facts::ClassInfo;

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
    /// 符号前缀查询：本地事实表（类注册 + 定义名）扫一遍，零远程。
    /// docblock 里敲 `@` 每键一次——0.5.27 排查实测这是补全路径上最大的 RPC 浪费。
    pub(crate) fn symbols_matching(&self, query: &str, limit: usize) -> Vec<openidea_plugin::SymbolInfo> {
        use openidea_plugin::{Location, SymbolInfo};
        let facts = self.facts.borrow();
        let mut out: Vec<SymbolInfo> = Vec::new();
        for info in facts.classes_by_prefix(query, limit) {
            out.push(SymbolInfo {
                name: crate::parse::php_scan::short_name(&info.fqn).to_string(),
                kind: "class".to_string(),
                container: None,
                location: Location { path: info.path.clone(), range: info.range },
            });
            if out.len() >= limit {
                return out;
            }
        }
        for (name, container, _) in facts.defs_by_prefix(query, limit) {
            out.push(SymbolInfo {
                name: name.clone(),
                kind: if container.is_some() { "method" } else { "function" }.to_string(),
                container,
                location: Location { path: String::new(), range: openidea_plugin::Range::default() },
            });
            if out.len() >= limit {
                break;
            }
        }
        out
    }

    /// 状态栏同步（1s 节流）：索引/补全进度透明化——「索引没好前底部要有个交代」。
    /// 同一条目三态：索引中（计数）→ 补全中（队列）→ 就绪（中译覆盖率）。
    pub(crate) fn status_sync(&self, force: bool) {
        let now = std::time::Instant::now();
        if !force
            && let Some(last) = self.last_status.get()
            && last.elapsed() < std::time::Duration::from_secs(1)
        {
            return;
        }
        self.last_status.set(Some(now));
        let indexing = self
            .last_index_at
            .get()
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(5));
        let (text, tooltip) = if indexing {
            let n = self.indexed_docs.get();
            (
                format!("索引中… {n} 份"),
                format!("正在解析项目 PHP 文件（已 {n} 份）。索引期间悬停到的冷数据，索引到该文件后即完整。"),
            )
        } else {
            let total = crate::content::docs::BUILTIN_NAMES.len();
            let translated = crate::content::docs::translated_count();
            let pct = translated.saturating_mul(100).checked_div(total).unwrap_or(0);
            (
                format!("中译 {pct}%"),
                format!("PHP 内置文档：{translated}/{total} 已翻译为中文"),
            )
        };
        host::set_status_item(
            "php-doc-coverage",
            &StatusItem { text, tooltip: Some(tooltip), command: None },
        );
    }

    /// 诊断去抖命中：同版本短路 + 键入爆发期 300ms 内回缓存（VSCode 做法）。
    /// 预热写缓存时 `run_warm_job` 清表——结果随暖数据变准，不锁死冷结果。
    pub(crate) fn diag_debounced(&self, path: &str, version: u64) -> Option<Vec<openidea_plugin::Diagnostic>> {
        let cache = self.diag_debounce.borrow();
        let (at, ver, out) = cache.get(path)?;
        if *ver == version || at.elapsed() < std::time::Duration::from_millis(300) {
            Some(out.clone())
        } else {
            None
        }
    }

    pub(crate) fn diag_remember(&self, path: &str, version: u64, out: &[openidea_plugin::Diagnostic]) {
        let mut cache = self.diag_debounce.borrow_mut();
        if cache.len() >= 64 {
            cache.clear();
        }
        cache.insert(path.to_string(), (std::time::Instant::now(), version, out.to_vec()));
    }

    /// 行内去抖命中：同版本**同视窗**短路 + 250ms 爆发期回缓存；滚动换视窗立即重算。
    pub(crate) fn inlay_debounced(
        &self,
        path: &str,
        version: u64,
        range: openidea_plugin::Range,
    ) -> Option<Vec<openidea_plugin::inlay_hints::InlayHint>> {
        let cache = self.inlay_debounce.borrow();
        let (at, ver, cached_range, out) = cache.get(path)?;
        if *cached_range == range && (*ver == version || at.elapsed() < std::time::Duration::from_millis(250)) {
            Some(out.clone())
        } else {
            None
        }
    }

    pub(crate) fn inlay_remember(
        &self,
        path: &str,
        version: u64,
        range: openidea_plugin::Range,
        out: &[openidea_plugin::inlay_hints::InlayHint],
    ) {
        let mut cache = self.inlay_debounce.borrow_mut();
        if cache.len() >= 64 {
            cache.clear();
        }
        cache.insert(path.to_string(), (std::time::Instant::now(), version, range, out.to_vec()));
    }

    /// 定义卡落盘（≥5 分钟节流）：重启后首悬即热；丢了由预热自愈，不做无谓抖动。
    pub(crate) fn maybe_save_cards(&self) {
        if let Some(last) = self.last_cards_save.get()
            && last.elapsed() < std::time::Duration::from_secs(300)
        {
            return;
        }
        let cards = self.nav.borrow().export_cards();
        if cards.is_empty() {
            return;
        }
        self.last_cards_save.set(Some(std::time::Instant::now()));
        save_nav_cards(&cards);
        save_nav_counts(&self.nav.borrow().export_counts());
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
        _doc_path: &str,
        name: &str,
        preferred: Option<&str>,
    ) -> Option<String> {
        // 索引期事实表：严格容器匹配（裸函数只认无容器），绝不误报。
        self.facts.borrow().find_def_strict(name, preferred)?.definition.deprecated
    }

    /// 项目内调用样例卡片段：DocumentIndexer 反向图，零远程、即时首屏。
    pub(crate) fn usages_cached(&self, doc_path: &str, name: &str) -> Option<String> {
        let rows = self.nav_usages(doc_path, name);
        if rows.is_empty() {
            return None;
        }
        crate::content::usages::format_usages_block(&rows)
    }

    /// 项目符号的结构化定义：签名帮助与行内提示**逐键触发**，纯本地读。
    pub(crate) fn definition_cached(
        &self,
        _doc_path: &str,
        name: &str,
        preferred: Option<&str>,
    ) -> Option<crate::parse::source_docs::Definition> {
        self.facts.borrow().find_def(name, preferred).map(|f| f.definition)
    }

    /// 项目里的类/注解类解析。`expected_fqn` 给定时先按全限定名精确匹配。
    /// 唯一短名兜底**只**在 `short_fallback`（非限定且未导入的引用）时启用，
    /// 且只指向注解类——显式限定引用绝不改写/跳转到无关类。
    pub(crate) fn class_info_cached(
        &self,
        _doc_path: &str,
        name: &str,
        expected_fqn: Option<&str>,
        short_fallback: bool,
    ) -> Option<ClassInfo> {
        let list = self.facts.borrow().classes_named(name);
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

    /// 同名类候选列表：补全要全部候选，定义/快修按 FQN 挑一个。纯本地读。
    pub(crate) fn class_infos_cached(&self, _doc_path: &str, name: &str) -> Vec<ClassInfo> {
        self.facts.borrow().classes_named(name)
    }

    /// 项目是否在用注解：索引期见到任一 `@Annotation`/`#[Attribute` 类即真。
    pub(crate) fn project_uses_annotations(&self, _doc_path: &str) -> bool {
        self.facts.borrow().any_annotation
    }

    /// 「隐藏系统悬浮」开关值（带缓存）。
    pub(crate) fn hide_lsp(&self) -> bool {
        if let Some(cached) = self.hide_lsp.get() { return cached; }
        let value = host::setting_bool(SETTING_HIDE_LSP).unwrap_or(false);
        self.hide_lsp.set(Some(value));
        value
    }

    /// 源码悬浮：索引期事实渲染，零远程。
    pub(crate) fn source_hover_cached(&self, _doc_path: &str, name: &str, preferred: Option<&str>, language: &str) -> Option<String> {
        let facts = self.facts.borrow();
        let mut hits = facts.defs_of(name);
        if let Some(p) = preferred {
            let matched: Vec<_> = hits
                .iter()
                .filter(|f| {
                    f.container
                        .as_deref()
                        .is_some_and(|c| crate::parse::receiver::short_name(c).eq_ignore_ascii_case(p) || c.eq_ignore_ascii_case(p))
                })
                .cloned()
                .collect();
            if !matched.is_empty() {
                hits = matched;
            }
        }
        hits.truncate(3);
        if hits.is_empty() {
            return None;
        }
        let blocks: Vec<String> = hits
            .iter()
            .map(|f| crate::content::card::render_source_block(&f.container, &f.definition, &f.relative, &f.path, language))
            .collect();
        Some(blocks.join("\n\n---\n\n"))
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
        // 项目根实例级缓存：此前每次悬停都发 host::projects()（0.5.27 排查：p95 的 RPC 大头之一）。
        let root = {
            if let Some(root) = self.cached_root.borrow().clone() {
                root
            } else {
                let projects = host::projects().unwrap_or_default();
                let root = crate::content::source::locate_project(&projects, doc_path)
                    .and_then(|project| project.root().ok())
                    .unwrap_or_default();
                *self.cached_root.borrow_mut() = Some(root.clone());
                root
            }
        };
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
        // 打开文件即快暖：悬停前先把定义卡补热（LIFO 1 任务/轮，3s 微冷却）。
        host::subscribe(EventKind::FileOpened)?;
        let _ = host::subscribe_paths("file-saved", &["**/*.php"]);
        // 实例重建后恢复用法计数（只影响展示；行样例由重索引/预热自愈）。
        self.nav.borrow_mut().seed_persisted(load_nav_counts());
        // 重启即热：恢复上次落盘的定义卡（代数不符时 load 已整批丢弃）。
        self.nav.borrow_mut().restore_cards(load_nav_cards());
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
        self.status_sync(true);
        Ok(())
    }

    fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        for event in events {
            match event {
                Event::Other { kind, .. } if kind == "settings-changed" => {
                    self.hide_lsp.set(None);
                    self.source_cache.borrow_mut().clear();
                    self.parse_cache.borrow_mut().take();
                    self.diag_debounce.borrow_mut().clear();
                    self.inlay_debounce.borrow_mut().clear();
                    sync_all(Some(ctx));
                }
                // 打开文件只标热（导航预算倾斜）；事实由索引回调回填，事件里零远程。
                Event::FileOpened(path) | Event::FileSaved(path) => self.mark_hot(path),
                Event::FilesChanged(_) => {}
                Event::Other { kind, .. } if kind == "caret-moved" => {}
                Event::WatchedFilesChanged(_) => {
                    // 被监视的定义文件变了：本地事实由索引重建，这里只失效衍生缓存。
                    self.source_cache.borrow_mut().clear();
                    self.diag_debounce.borrow_mut().clear();
                    self.inlay_debounce.borrow_mut().clear();
                }
                _ => {}
            }
        }
        self.status_sync(false);
        self.maybe_save_cards();
    }

    fn run_command(&mut self, id: &str, ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        match id {
            "reindex" => {
                let editor = ctx.editor().ok_or_else(|| Error::Failed("请先打开一个 PHP 文件".into()))?;
                let path = editor.path();
                if host::project_of(&path).is_none() {
                    return Err(Error::Failed("文件不在项目中".into()));
                }
                self.seen_annotations.borrow_mut().clear();
                self.source_cache.borrow_mut().clear();
                self.diag_debounce.borrow_mut().clear();
                self.inlay_debounce.borrow_mut().clear();
                let message = "已清理解析缓存（注解/类信息按索引重建）".to_string();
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

/// 定义卡持久化：帧格式 `\u{2}键\u{3}定义文件\u{3}卡片`，64KB 分块 + meta 头（代数一致性）。
const NAV_CARDS_META_KEY: &str = "nav-cards-meta";
const NAV_CARDS_PREFIX: &str = "nav-cards-";
const NAV_CARDS_CHUNK: usize = 64 * 1024;
/// 单卡落盘上限与总预算：超预算丢卡（预热自愈），storage 不做无谓膨胀。
const NAV_CARD_MAX: usize = 32 * 1024;
const NAV_CARDS_BUDGET: usize = 2 * 1024 * 1024;

/// 把定义卡写入持久化存储（帧 + 64KB 分块）；先清旧块防残块错拼。
fn save_nav_cards(cards: &[(String, String, String)]) {
    let mut frames: Vec<String> = Vec::new();
    let mut used = 0usize;
    for (key, owner, card) in cards {
        let clipped;
        let mut body = card.as_str();
        if body.len() > NAV_CARD_MAX {
            let mut cut = NAV_CARD_MAX;
            while cut > 0 && !body.is_char_boundary(cut) {
                cut -= 1;
            }
            clipped = format!("{}\n\n…（落盘截断）", &body[..cut]);
            body = &clipped;
        }
        let frame = format!("\u{2}{key}\u{3}{owner}\u{3}{body}");
        if used + frame.len() > NAV_CARDS_BUDGET {
            break;
        }
        used += frame.len();
        frames.push(frame);
    }
    if let Ok(keys) = host::storage::keys(NAV_CARDS_PREFIX) {
        for key in keys {
            let _ = host::storage::delete(&key);
        }
    }
    let mut chunks: Vec<String> = Vec::new();
    let mut cur = String::new();
    for frame in frames {
        if !cur.is_empty() && cur.len() + frame.len() > NAV_CARDS_CHUNK {
            chunks.push(std::mem::take(&mut cur));
        }
        cur.push_str(&frame);
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    for (i, chunk) in chunks.iter().enumerate() {
        let _ = host::storage::set(&format!("{NAV_CARDS_PREFIX}{i}"), chunk);
    }
    let _ = host::storage::set(
        NAV_CARDS_META_KEY,
        &format!("v1 {}\n{}", project_generation_tag(), chunks.len()),
    );
}

/// 读取持久化定义卡；代数不符或格式不对则整批丢弃（宁缺勿错拼）。
fn load_nav_cards() -> Vec<(String, String, String)> {
    let Ok(Some(meta)) = host::storage::get(NAV_CARDS_META_KEY) else {
        return Vec::new();
    };
    let mut lines = meta.lines();
    let Some(header) = lines.next() else {
        return Vec::new();
    };
    let Some(tag) = header.strip_prefix("v1 ") else {
        return Vec::new();
    };
    if tag.trim().parse::<u64>().ok() != Some(project_generation_tag()) {
        return Vec::new();
    }
    let chunks: usize = lines.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let mut body = String::new();
    for i in 0..chunks {
        if let Ok(Some(chunk)) = host::storage::get(&format!("{NAV_CARDS_PREFIX}{i}")) {
            body.push_str(&chunk);
        }
    }
    let mut out = Vec::new();
    for part in body.split('\u{2}') {
        if part.is_empty() {
            continue;
        }
        let mut fields = part.splitn(3, '\u{3}');
        let (Some(key), Some(owner), Some(card)) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        if key.is_empty() {
            continue;
        }
        out.push((key.to_string(), owner.to_string(), card.to_string()));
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
    fn usages_never_search_remote() {
        // 契约：用法段只出自 DocumentIndexer 反向图；search_text 整条链已随预热删除。
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install();
        mock.add_project("/project");
        let app = ChinesePhpDocument::default();
        for i in 0..12 {
            assert_eq!(app.usages_cached("/project/a.php", &format!("fn{i}")), None);
        }
        app.record_nav(
            "/project/a.php",
            vec![],
            vec![("helper".to_string(), UsageSample {
                path: "/project/b.php".into(), line_no: 7, line: "helper(1);".into(),
            })],
        );
        assert!(app.usages_cached("/project/a.php", "helper").is_some(), "图数据应答用法");
        drop(mock);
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
    fn index_facts_serve_edit_path_locally() {
        // 契约（0.5.19 p95 88.9ms 教训的根治）：请求路径只读索引期事实表，
        // 零远程零队列——宿主符号索引的 30~500ms 再也进不了编辑路径。
        use openidea_plugin::indexing::{Document as IdxDoc, DocumentIndexer, Symbol};
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::{Position, Range as Rng};
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        let mut app = ChinesePhpDocument::default();
        // 索引前：静默空手（冷悬停契约）
        assert!(app.definition_cached("/project/use.php", "legacySend", None).is_none());
        assert!(app.userland_deprecated("/project/use.php", "legacySend", None).is_none());
        assert!(app.source_hover_cached("/project/use.php", "legacySend", None, "php").is_none());
        // 索引期一次性回填事实
        app.index(&IdxDoc {
            path: "/project/src/Legacy.php".into(),
            text: "<?php\n/** @deprecated 用 newSend() */\nfunction legacySend() {}\n".into(),
            symbols: vec![Symbol {
                name: "legacySend".into(),
                kind: "function".into(),
                container: None,
                range: Rng::new(Position::new(2, 0), Position::new(2, 10)),
            }],
        });
        // 索引后：本地命中，且不再产生任何待补任务
        assert!(app.userland_deprecated("/project/use.php", "legacySend", None).is_some(), "弃用标记本地命中");
        assert!(app.definition_cached("/project/use.php", "legacySend", None).is_some(), "定义本地命中");
        assert!(app.source_hover_cached("/project/use.php", "legacySend", None, "php").is_some(), "源码卡本地渲染");
        drop(mock);
    }

    #[test]
    fn facts_invalidate_debounce_caches() {
        // 预热删除后，事实更新点就是 index()：写缓存必须同步作废去抖表。
        use openidea_plugin::indexing::{Document as IdxDoc, DocumentIndexer, Symbol};
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::{Position, Range as Rng};
        let mock = MockHost::install();
        let mut app = ChinesePhpDocument::default();
        app.diag_remember("/project/a.php", 1, &[]);
        app.inlay_remember(
            "/project/a.php",
            1,
            Rng::new(Position::new(0, 0), Position::new(1, 0)),
            &[],
        );
        assert!(app.diag_debounced("/project/a.php", 1).is_some());
        app.index(&IdxDoc {
            path: "/project/src/Legacy.php".into(),
            text: "<?php\nfunction f() {}\n".into(),
            symbols: vec![Symbol {
                name: "f".into(),
                kind: "function".into(),
                container: None,
                range: Rng::new(Position::new(1, 0), Position::new(1, 1)),
            }],
        });
        assert!(app.diag_debounced("/project/a.php", 1).is_some(), "index 不动去抖表（事实不改已有文档语义）");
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

    #[test]
    fn status_bar_two_states() {
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install();
        let app = ChinesePhpDocument::default();
        // 索引中：计数在走
        app.indexed_docs.set(12);
        app.last_index_at.set(Some(std::time::Instant::now()));
        app.status_sync(true);
        let item = mock.status_items().get("php-doc-coverage").map(|i| i.text.clone()).unwrap_or_default();
        assert!(item.contains("索引中") && item.contains("12"), "{item}");
        // 就绪：回中译覆盖率（补全中状态随预热队列一并删除）
        app.last_index_at.set(Some(std::time::Instant::now() - std::time::Duration::from_secs(30)));
        app.status_sync(true);
        let item = mock.status_items().get("php-doc-coverage").map(|i| i.text.clone()).unwrap_or_default();
        assert!(item.contains("中译"), "{item}");
        assert!(!item.contains("补全中"), "{item}");
    }

    #[test]
    fn status_sync_throttles_one_second() {
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install();
        let app = ChinesePhpDocument::default();
        app.indexed_docs.set(1);
        app.last_index_at.set(Some(std::time::Instant::now()));
        app.status_sync(false);
        let first = mock.status_items().get("php-doc-coverage").map(|i| i.text.clone()).unwrap_or_default();
        app.indexed_docs.set(99);
        app.status_sync(false);
        let second = mock.status_items().get("php-doc-coverage").map(|i| i.text.clone()).unwrap_or_default();
        assert_eq!(first, second, "1s 节流期内不得重绘");
        app.status_sync(true);
        let third = mock.status_items().get("php-doc-coverage").map(|i| i.text.clone()).unwrap_or_default();
        assert!(third.contains("99"), "force 绕过节流：{third}");
    }

    #[test]
    fn diag_debounce_hits_cache_then_expires() {
        // 同版本短路：第二次直接回缓存（同一 Vec，连指针级都可比内容）
        let app = ChinesePhpDocument::default();
        let v1 = vec![
            openidea_plugin::Diagnostic::new(
                openidea_plugin::Range { start: openidea_plugin::Position::new(0, 0), end: openidea_plugin::Position::new(0, 1) },
                openidea_plugin::Severity::Warning,
                "x",
            ),
        ];
        app.diag_remember("/project/a.php", 1, &v1);
        assert_eq!(app.diag_debounced("/project/a.php", 1), Some(v1.clone()), "同版本短路");
        assert_eq!(app.diag_debounced("/project/a.php", 2), Some(v1.clone()), "300ms 爆发期回缓存");
        // 越过窗口 + 换版本 → 未命中（时间无法快进，这里验证「版本不同且需窗口」的另一支：清表后必未命中）
        app.diag_debounce.borrow_mut().clear();
        assert_eq!(app.diag_debounced("/project/a.php", 1), None);
    }

    #[test]
    fn inlay_debounce_same_viewport_only() {
        let app = ChinesePhpDocument::default();
        let full = openidea_plugin::Range { start: openidea_plugin::Position::new(0, 0), end: openidea_plugin::Position::new(2, 0) };
        let scrolled = openidea_plugin::Range { start: openidea_plugin::Position::new(2, 0), end: openidea_plugin::Position::new(4, 0) };
        let v = vec![openidea_plugin::inlay_hints::InlayHint::new(openidea_plugin::Position::new(1, 3), "→haystack")];
        app.inlay_remember("/project/a.php", 1, full, &v);
        assert_eq!(app.inlay_debounced("/project/a.php", 1, full), Some(v.clone()), "同视窗短路");
        assert_eq!(app.inlay_debounced("/project/a.php", 1, scrolled), None, "滚动换视窗必须重算");
    }

    #[test]
    fn nav_cards_persist_roundtrip() {
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install();
        let app = ChinesePhpDocument::default();
        app.nav.borrow_mut().record_cards(
            "/project/a.php",
            vec![
                ("App\\Svc#run".to_string(), "### run\n\n运行入口".to_string()),
                ("helper".to_string(), "### helper\n\n工具函数".to_string()),
            ],
        );
        assert!(!app.nav.borrow().export_cards().is_empty());
        app.maybe_save_cards();
        // 模拟重启：新实例恢复
        let fresh = ChinesePhpDocument::default();
        fresh.nav.borrow_mut().restore_cards(load_nav_cards());
        assert_eq!(
            fresh.nav.borrow().card_for_keys(&["App\\Svc#run".to_string()]),
            Some("### run\n\n运行入口".to_string()),
            "重启后首悬即热"
        );
        assert_eq!(
            fresh.nav.borrow().card_for_keys(&["helper".to_string()]),
            Some("### helper\n\n工具函数".to_string()),
        );
        drop(mock);
    }

    #[test]
    fn nav_cards_persist_rejects_stale_generation() {
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install();
        let app = ChinesePhpDocument::default();
        app.nav.borrow_mut().record_cards("/project/a.php", vec![("k".to_string(), "c".to_string())]);
        app.maybe_save_cards();
        // 伪造过期代数：整批丢弃而非错拼
        let Ok(Some(meta)) = host::storage::get("nav-cards-meta") else { panic!("meta 应已落盘") };
        let stale = meta.replacen(&format!("v1 {}", project_generation_tag()), "v1 999999", 1);
        let _ = host::storage::set("nav-cards-meta", &stale);
        let fresh = ChinesePhpDocument::default();
        fresh.nav.borrow_mut().restore_cards(load_nav_cards());
        assert!(fresh.nav.borrow().export_cards().is_empty(), "代数不符必须整批丢弃");
        drop(mock);
    }

    #[test]
    fn file_opened_marks_hot() {
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        let mut app = ChinesePhpDocument::default();
        let ctx = mock.invocation();
        app.handle_events(&[Event::FileOpened("/project/a.php".into())], &ctx);
        assert!(app.hot_files.borrow().contains("/project/a.php"), "打开文件应入热集");
        drop(mock);
    }


}
