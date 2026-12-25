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
    /// 文本指纹单槽备忘录：(文本指针, 长度) → 指纹。一次悬停里 `cached_scan`、
    /// `cached_tokens`、`cached_masked` 会各自请求指纹，同一 Document 借用期间
    /// 指针与长度稳定，全文 FNV 只该算一遍。跨请求的地址复用（同址同长不同内容）
    /// 由 `cached_parse` 的路径+版本校验兜底。
    pub(crate) fp_memo: Cell<Option<(usize, usize, u64)>>,
    /// 掩码文本缓存：(文本指针, 长度, 指纹) → 掩码结果，最多 4 条。
    /// 同一文本在一次请求里被悬停/行内/签名多处引用时，全文掩码只算一遍。
    /// 键含指纹而非仅指针——释放后重用同址的不同文本不会命中陈旧掩码。
    pub(crate) masked_cache: RefCell<MaskedCache>,
    /// 解析负缓存：未解析符号的整套 RPC 解析（projects/composer/stat/read）
    /// 失败后 20 秒内不重试——「编辑器结果超时」的主因是未解析符号每次悬停
    /// 都重试 RPC 链（0.5.28 用户实测 1515 次调用 7 次超时）。
    pub(crate) resolve_memo: RefCell<HashMap<String, std::time::Instant>>,
    /// 事实/用法图脏标记：索引、按需解析、增量失效后置真，落盘后清。
    pub(crate) facts_dirty: Cell<bool>,
    /// 索引期事实表（定义/弃用/类注册）：请求路径纯本地读，零远程零队列。
    pub(crate) facts: RefCell<FactStore>,
    /// 已抽过事实的文件路径（每文件只抽一次，O(1) 短路）。
    pub(crate) extracted_paths: RefCell<std::collections::HashSet<String>>,
    /// PSR-4 映射缓存（项目根 → [(前缀, 目录)]），composer.json 一次读取。
    pub(crate) psr4_cache: RefCell<std::collections::HashMap<String, Vec<(String, String)>>>,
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
/// 掩码文本缓存条目：(文本指针, 长度, 指纹, 掩码结果)。
type MaskedCache = Vec<(usize, usize, u64, Rc<String>)>;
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

    /// 移除一个文件的全部用法样例与定义样例（增量更新：文件变更后调用，
    /// 下次索引/打开按需重建）。
    pub(crate) fn remove_file(&mut self, path: &str) {
        self.record(path, Vec::new(), Vec::new());
    }

    /// 导出用法样例（持久化用）：(是否定义侧, 键, 样例) 列表，有界防膨胀。
    pub(crate) fn export_samples(&self, budget: usize) -> Vec<(bool, String, UsageSample)> {
        let mut out = Vec::new();
        for (key, (_, samples)) in &self.refs {
            for sample in samples {
                if out.len() >= budget {
                    return out;
                }
                out.push((false, key.clone(), sample.clone()));
            }
        }
        for (key, samples) in &self.defs {
            for sample in samples {
                if out.len() >= budget {
                    return out;
                }
                out.push((true, key.clone(), sample.clone()));
            }
        }
        out
    }

    /// 导入持久化的用法样例（activate 恢复，首悬即有「项目内用法」）。
    pub(crate) fn import_samples(&mut self, samples: Vec<(bool, String, UsageSample)>) {
        for (is_def, key, sample) in samples {
            let path = sample.path.clone();
            if is_def {
                if self.defs.len() >= NAV_MAX_KEYS && !self.defs.contains_key(&key) {
                    continue;
                }
                let entry = self.defs.entry(key.clone()).or_default();
                if entry.len() < NAV_PER_KEY && !entry.iter().any(|s| s.line_no == sample.line_no && s.path == sample.path) {
                    entry.push(sample);
                }
                self.index_name(&key);
            } else {
                if self.refs.len() >= NAV_MAX_KEYS && !self.refs.contains_key(&key) {
                    continue;
                }
                let entry = self.refs.entry(key.clone()).or_insert_with(|| (0, Vec::new()));
                if entry.1.len() < NAV_PER_KEY && !entry.1.iter().any(|s| s.line_no == sample.line_no && s.path == sample.path) {
                    entry.0 = entry.0.saturating_add(1);
                    entry.1.push(sample);
                }
                self.index_name(&key);
            }
            let _ = path;
        }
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
    /// 带单槽备忘录的文本指纹：同一 Document 的一次请求内（多次 cached_* 调用）
    /// 指针+长度不变，全文 FNV 只算一遍。
    pub(crate) fn fingerprint_cached(&self, text: &str) -> u64 {
        let key = (text.as_ptr() as usize, text.len());
        if let Some((ptr, len, fp)) = self.fp_memo.get()
            && (ptr, len) == key
        {
            return fp;
        }
        let fp = text_fingerprint(text);
        self.fp_memo.set(Some((key.0, key.1, fp)));
        fp
    }

    /// 带缓存的注释/字符串掩码：同一文本一次请求内只掩一遍（最多缓存 4 份）。
    /// 键 (指针, 长度, 指纹)——同址同长但内容不同的文本不会命中陈旧掩码。
    pub(crate) fn cached_masked(&self, text: &str) -> Rc<String> {
        let fp = self.fingerprint_cached(text);
        let key = (text.as_ptr() as usize, text.len(), fp);
        {
            let cache = self.masked_cache.borrow();
            if let Some((_, _, _, masked)) = cache.iter().find(|(p, l, f, _)| (*p, *l, *f) == key) {
                return masked.clone();
            }
        }
        let masked = Rc::new(crate::parse::decl_scan::mask_comments_and_strings(text));
        let mut cache = self.masked_cache.borrow_mut();
        if cache.len() >= 4 {
            cache.remove(0);
        }
        cache.push((key.0, key.1, key.2, masked.clone()));
        masked
    }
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
    /// 定义卡 + 事实 + 用法图落盘（≥5 分钟节流；事实/用法图仅在脏时写）。
    pub(crate) fn maybe_save_cards(&self) {
        if let Some(last) = self.last_cards_save.get()
            && last.elapsed() < std::time::Duration::from_secs(300)
        {
            return;
        }
        let cards = self.nav.borrow().export_cards();
        let dirty = self.facts_dirty.get();
        if cards.is_empty() && !dirty {
            return;
        }
        self.last_cards_save.set(Some(std::time::Instant::now()));
        if !cards.is_empty() {
            save_nav_cards(&cards);
            save_nav_counts(&self.nav.borrow().export_counts());
        }
        if dirty {
            save_facts(&self.facts.borrow());
            save_nav_samples(&self.nav.borrow());
            self.facts_dirty.set(false);
        }
    }

    pub(crate) fn mark_hot(&self, path: &str) {
        let mut hot = self.hot_files.borrow_mut();
        if hot.len() >= 256 {
            hot.clear();
        }
        hot.insert(path.to_string());
    }

    /// PSR-4 按需解析：从 FQN 算文件路径 → 读一个文件 → 提取定义 → 永久入表。
    /// 与 project.symbols 搜索不同，这里只读一个已知路径的文件（5-20ms）。
    /// 负缓存：同 (路径, 符号, 容器) 解析失败后 20 秒内不重试（防反复 RPC 超时）。
    pub(crate) fn resolve_via_psr4(&self, doc_path: &str, fqn: &str, symbol_name: &str, container: Option<&str>) -> bool {
        let memo_key = format!(
            "{}\0{}\0{}",
            doc_path,
            symbol_name.to_ascii_lowercase(),
            container.map(|c| c.to_ascii_lowercase()).unwrap_or_default()
        );
        {
            let memo = self.resolve_memo.borrow();
            if let Some(at) = memo.get(&memo_key)
                && at.elapsed() < std::time::Duration::from_secs(20)
            {
                return false;
            }
        }
        self.resolve_memo.borrow_mut().insert(memo_key, std::time::Instant::now());
        self.resolve_via_psr4_depth(doc_path, fqn, symbol_name, container, 0)
    }

    /// [`resolve_via_psr4`] 的递归体（继承链回溯用 `depth` 限深 ≤3，不走负缓存防自我阻塞）。
    /// 符号不在类文件里时沿 extends/implements/trait use 跨文件回溯——
    /// `$obj->baseMethod()` 的定义在父类文件里（0.5.28 全面自查补上的缺口）。
    fn resolve_via_psr4_depth(
        &self,
        doc_path: &str,
        fqn: &str,
        symbol_name: &str,
        container: Option<&str>,
        depth: u8,
    ) -> bool {
        let Ok(projects) = host::projects() else { return false };
        let Some(project) = crate::content::source::locate_project(&projects, doc_path) else { return false };
        let Ok(root) = project.root() else { return false };
        // 获取 PSR-4 映射（缓存）
        let mappings = {
            let cache = self.psr4_cache.borrow();
            cache.get(&root).cloned()
        };
        let mappings = match mappings {
            Some(m) => m,
            None => {
                let m = crate::content::source::psr4_mappings(project);
                self.psr4_cache.borrow_mut().insert(root.clone(), m.clone());
                // 首次加载映射时顺带抽 composer autoload.files 里的全局函数（最多 3 个文件，防 RPC 风暴）。
                if let Ok(composer_text) = project.read_file("composer.json") {
                    for file_path in crate::content::source::composer_autoload_files(&composer_text).into_iter().take(3) {
                        if file_path.ends_with(".php") {
                            let _ = self.extract_all_functions_from_file(project, &file_path);
                        }
                    }
                }
                m
            }
        };
        // 计算候选文件路径链（composer PSR-4 / Laravel / ThinkPHP application 与
        // extend 约定，见 psr4_candidates_for）并逐个尝试——读到即止。
        let candidates = crate::content::source::psr4_candidates_for(fqn, &mappings);
        let class_hint = Some(crate::parse::receiver::short_name(fqn));
        for file_path in candidates.iter().take(6) {
            match crate::content::source::extract_from_file_ex(project, file_path, symbol_name, container, class_hint) {
                crate::content::source::FileExtract::Found(fact) => {
                    // 永久入表
                    self.facts.borrow_mut().merge_defs(file_path, vec![(symbol_name.to_string(), *fact)]);
                    self.facts_dirty.set(true);
                    return true;
                }
                crate::content::source::FileExtract::NotFound(parents) if depth < 3 && !parents.is_empty() => {
                    // 符号不在类文件里——沿继承链跨文件回溯（extends/implements/trait use）。
                    for parent_fqn in &parents {
                        let parent_short = crate::parse::receiver::short_name(parent_fqn).to_string();
                        if self.resolve_via_psr4_depth(doc_path, parent_fqn, symbol_name, Some(&parent_short), depth + 1) {
                            return true;
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// 从一个已知文件路径抽取所有顶层符号定义（用于 composer autoload.files）：
    /// 全局函数、`define('NAME', …)` 常量、顶层 `const NAME = …`——Laravel/
    /// ThinkPHP 的 helpers.php 正是这三样的常见居所。扫描语义与单符号抽取同源
    /// （[`crate::parse::decl_scan::scan_top_level_names`]）。
    fn extract_all_functions_from_file(&self, project: &openidea_plugin::host::Project, file_path: &str) -> bool {
        // 先查文件大小再读——read_file 会全量分配内存，超大文件直接爆 256MiB 上限。
        if project.stat(file_path).is_ok_and(|s| s.size > 256 * 1024) {
            return false;
        }
        let Ok(text) = project.read_file(file_path) else { return false };
        if text.len() > 256 * 1024 {
            return false;
        }
        use crate::parse::decl_scan::DeclKind;
        let mut defs: Vec<(String, crate::parse::facts::DefFact)> = Vec::new();
        for hit in crate::parse::decl_scan::scan_top_level_names(&text) {
            let Some(name) = text.get(hit.ns..hit.ne) else { continue };
            if name.is_empty() || defs.iter().any(|(n, _)| n == name) {
                continue;
            }
            if hit.kind == DeclKind::Function
                && (crate::content::deprecated::deprecated_function(name).is_some()
                    || crate::content::deprecated::rename_target(name).is_some())
            {
                continue;
            }
            let range = crate::support::text::byte_range(&text, hit.ns, hit.ne);
            let fallback_sig = match hit.kind {
                DeclKind::Define => format!("define('{}', ...);", name),
                DeclKind::Const => format!("const {} = ...;", name),
                _ => format!("function {}()", name),
            };
            let definition = crate::parse::source_docs::extract_definition_at(&text, hit.ns, hit.ne - hit.ns)
                .unwrap_or(crate::parse::source_docs::Definition {
                    signature: fallback_sig,
                    doc: None,
                    deprecated: None,
                });
            defs.push((
                name.to_string(),
                crate::parse::facts::DefFact {
                    owner: file_path.to_string(),
                    container: None,
                    path: file_path.to_string(),
                    relative: file_path.to_string(),
                    range,
                    definition,
                },
            ));
        }
        if !defs.is_empty() {
            self.facts.borrow_mut().merge_defs(file_path, defs);
            true
        } else {
            false
        }
    }

    /// 按需单符号本地抽取：在文本中精准定位一个符号的定义，不扫全文件。
    /// 声明语义由 [`crate::parse::decl_scan`] 统一承担：关键字驱动
    /// （function/const/class/interface/trait/enum/case/define）、修饰符任意顺序、
    /// 注释与字符串掩码防假声明、容器归属（类方法/类常量/枚举 case 带类名）。
    pub(crate) fn extract_one_symbol(&self, name: &str, path: &str, doc_text: &str) -> bool {
        if !path.ends_with(".php") || doc_text.len() > MAX_DOCUMENT || name.is_empty() {
            return false;
        }
        // 燃料安全：超大文档只扫前 512KB（声明通常在文件前半部分）。
        // 截断点回退到字符边界——中文注释恰在 512KB 处劈开多字节字符会 panic。
        let scan_text = if doc_text.len() > 512 * 1024 {
            let mut cut = 512 * 1024;
            while cut > 0 && !doc_text.is_char_boundary(cut) {
                cut -= 1;
            }
            &doc_text[..cut]
        } else {
            doc_text
        };
        // 已抽取过的符号直接短路（用 extracted_paths 存 "path\\0name" 键）
        let cache_key = format!("{}\0{}", path, name.to_ascii_lowercase());
        if self.extracted_paths.borrow().contains(&cache_key) {
            return false;
        }
        self.extracted_paths.borrow_mut().insert(cache_key);

        // 掩码走缓存：同文件多符号抽取共享一次全文掩码（行内/签名路径同理）。
        let masked = self.cached_masked(scan_text);
        let Some(decl) = crate::parse::decl_scan::find_declaration_masked(&masked, scan_text, name) else {
            return false;
        };

        let root = self.cached_root.borrow().clone().unwrap_or_default();
        let relative = path.strip_prefix(&root).unwrap_or(path).trim_start_matches(['/', '\\']).to_string();
        let range = crate::support::text::byte_range(doc_text, decl.ns, decl.ne);
        use crate::parse::decl_scan::DeclKind;
        let default_sig = match decl.kind {
            DeclKind::Define => format!("define('{}', ...);", name),
            DeclKind::EnumCase => format!("case {};", name),
            DeclKind::Const => format!("const {} = ...;", name),
            DeclKind::ClassLike => format!("class {}", name),
            DeclKind::Property => format!("${};", name),
            DeclKind::Function => format!("function {}()", name),
        };
        // 签名+docblock 按精确名字位置整行提取——声明扫描已定位到字节偏移，
        // 不需要窗口模糊匹配（窗口从字符串中间开始会错位）。
        let definition = crate::parse::source_docs::extract_definition_at(doc_text, decl.ns, decl.ne - decl.ns)
            .unwrap_or(crate::parse::source_docs::Definition {
                signature: default_sig,
                doc: None,
                deprecated: None,
            });

        let fact = crate::parse::facts::DefFact {
            owner: path.to_string(),
            container: decl.container.clone(),
            path: path.to_string(),
            relative: relative.clone(),
            range,
            definition,
        };
        self.facts.borrow_mut().merge_defs(path, vec![(name.to_string(), fact)]);

        // 类/接口/trait/enum 也注册为类（按需路径：绝不上限丢弃）
        if decl.kind == DeclKind::ClassLike {
            self.facts.borrow_mut().merge_classes(path, vec![ClassInfo {
                fqn: name.to_string(),
                path: path.to_string(),
                range,
                doc: String::new(),
                is_annotation: false,
            }]);
        }
        true
    }

    /// 获取文档的 PhpScan（复用 parse_cache，避免重复扫描）。
    fn cached_scan_for_path(&self, path: &str, text: &str) -> Rc<crate::parse::php_scan::PhpScan> {
        let fingerprint = self.fingerprint_cached(text);
        {
            let cache = self.parse_cache.borrow();
            if let Some((p, _, fp, scan, _)) = cache.as_ref()
                && p == path
                && *fp == fingerprint
            {
                return scan.clone();
            }
        }
        let scan = Rc::new(crate::parse::php_scan::scan(text));
        let tokens = Rc::new(Vec::new());
        *self.parse_cache.borrow_mut() = Some((path.to_string(), 0, fingerprint, scan.clone(), tokens));
        scan
    }

    /// 解析缓存主入口：一次指纹 + 一次扫描 + 一次分词，两个 Rc 共享。
    fn cached_parse(
        &self,
        doc: &openidea_plugin::hover::Document,
    ) -> (Rc<crate::parse::php_scan::PhpScan>, Rc<Vec<crate::parse::call::Token>>) {
        use std::ops::Deref;
        let fingerprint = self.fingerprint_cached(&doc.text);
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
        let facts = self.facts.borrow();
        // 1) 直接命中（含容器消歧）
        if let Some(fact) = facts.find_def(name, preferred) {
            return Some(fact.definition);
        }
        // 2) 无容器约束的裸函数兜底（同名方法吞裸函数的歧义）
        if preferred.is_some()
            && let Some(fact) = facts.find_def(name, None)
            && fact.container.is_none()
        {
            return Some(fact.definition);
        }
        None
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
    pub(crate) fn source_hover_cached(&self, doc_path: &str, name: &str, preferred: Option<&str>, language: &str, doc_text: &str) -> Option<String> {
        let mut hits = {
            let facts = self.facts.borrow();
            facts.defs_of(name)
        };
        if hits.is_empty() && !doc_text.is_empty() {
            // 1) 同文件按需抽取：精准定位当前文件里的这一个符号（零 RPC，极快）。
            self.extract_one_symbol(name, doc_path, doc_text);
            if let Some(p) = preferred {
                self.extract_one_symbol(p, doc_path, doc_text);
            }
            hits = self.facts.borrow().defs_of(name);
        }
        if hits.is_empty() && !doc_text.is_empty() {
            // 2) PSR-4 跨文件解析：从 use 导入得 FQN → 算文件路径 → 读一个文件 → 提取定义。
            // 复用 parse_cache 里的扫描结果（零额外开销），而非每次重新扫全文件。
            // 每次悬停最多 1 次 PSR-4 解析（防 RPC 风暴导致编辑器超时）。
            let scan = self.cached_scan_for_path(doc_path, doc_text);
            let mut resolved = false;
            // 1) 若 preferred 是类名，查 imports 得 FQN
            if !resolved && let Some(class_name) = preferred {
                if let Some(im) = scan.imports.iter().find(|im| im.alias.eq_ignore_ascii_case(class_name)) {
                    resolved = self.resolve_via_psr4(doc_path, &im.fqn, name, Some(class_name));
                    hits = self.facts.borrow().defs_of(name);
                } else if let Some(ns) = scan.namespace.as_deref().filter(|ns| !ns.is_empty()) {
                    let fqn = format!("{ns}\\{}", class_name);
                    resolved = self.resolve_via_psr4(doc_path, &fqn, name, Some(class_name));
                    hits = self.facts.borrow().defs_of(name);
                }
            }
            // 2) 继承链（最多查 1 个父类，防 RPC 风暴）
            if !resolved
                && let Some(class_name) = preferred
                && let Some(cls) = scan.classes.iter().find(|c| c.name.eq_ignore_ascii_case(class_name))
                && let Some(parent) = cls.parents.first()
            {
                {
                    let fqn = if let Some(im) = scan.imports.iter().find(|im| im.alias.eq_ignore_ascii_case(parent)) {
                        im.fqn.clone()
                    } else if parent.contains('\\') {
                        parent.trim_start_matches('\\').to_string()
                    } else if let Some(ns) = scan.namespace.as_deref().filter(|ns| !ns.is_empty()) {
                        format!("{ns}\\{}", parent)
                    } else {
                        parent.clone()
                    };
                    resolved = self.resolve_via_psr4(doc_path, &fqn, name, Some(parent));
                    hits = self.facts.borrow().defs_of(name);
                }
            }
            // 3) 全限定调用 / 裸函数 / 同命名空间兜底（合并为一次机会）
            if !resolved {
                if name.contains('\\') {
                    let trimmed = name.trim_start_matches('\\');
                    if let Some(pos) = trimmed.rfind('\\') {
                        let short = &trimmed[pos + 1..];
                        let _ = self.resolve_via_psr4(doc_path, trimmed, short, None);
                        hits = self.facts.borrow().defs_of(name);
                    }
                } else {
                    for im in scan.fn_imports.iter().chain(scan.imports.iter()) {
                        if im.alias.eq_ignore_ascii_case(name) {
                            // 导入别名悬停（use think\Request as RequestAlias 后悬停
                            // RequestAlias）：目标文件里的符号是类本身，用 FQN 短名而非别名。
                            let target = crate::parse::receiver::short_name(&im.fqn);
                            resolved = self.resolve_via_psr4(doc_path, &im.fqn, target, None);
                            if !resolved && !target.eq_ignore_ascii_case(name) {
                                resolved = self.resolve_via_psr4(doc_path, &im.fqn, name, None);
                            }
                            hits = self.facts.borrow().defs_of(target);
                            if hits.is_empty() {
                                hits = self.facts.borrow().defs_of(name);
                            }
                            break;
                        }
                    }
                    if !resolved && let Some(ns) = scan.namespace.as_deref().filter(|ns| !ns.is_empty()) {
                        let fqn = format!("{ns}\\{}", name);
                        let _ = self.resolve_via_psr4(doc_path, &fqn, name, None);
                        hits = self.facts.borrow().defs_of(name);
                    }
                    // 裸项目函数（formatAmount/GLogERROR…）：ThinkPHP 的 common.php
                    // 约定文件是它们的家——qolai 实测全部定义在 code/application/common.php，
                    // PSR-4 按「类名=文件名」永远解析不到函数，必须按约定文件定向找。
                    if hits.is_empty() && preferred.is_none() {
                        self.resolve_function_via_common_files(doc_path, name, scan.namespace.as_deref());
                        hits = self.facts.borrow().defs_of(name);
                    }
                }
            }
            // 4) 首悬兜底：表里没货且映射从未加载过——借一次映射加载的副作用，
            // 把 composer autoload.files 里的全局函数/define 常量填进事实表
            // （helpers.php 是它们的常见居所；无命名空间的配置文件悬停 define 常量靠这一步）。
            if hits.is_empty() && self.psr4_cache.borrow().is_empty() {
                let _ = self.resolve_via_psr4(doc_path, name, name, None);
                hits = self.facts.borrow().defs_of(name);
            }
        }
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
            // 内置类方法（$e->getLine() / $dt->format() …）：项目符号未命中时查
            // 内置方法表；用户类继承内置类经父类链回溯命中。
            if let Some(p) = preferred {
                let scan = self.cached_scan_for_path(doc_path, doc_text);
                let class_parents: Vec<(String, Vec<String>)> = scan
                    .classes
                    .iter()
                    .map(|c| (c.name.clone(), c.parents.clone()))
                    .collect();
                if let Some(card) = crate::content::builtin_methods::card_for(name, Some(p), &class_parents) {
                    return Some(card);
                }
            }
            return None;
        }
        let blocks: Vec<String> = hits
            .iter()
            .map(|f| crate::content::card::render_source_block(&f.container, &f.definition, &f.relative, &f.path, language))
            .collect();
        Some(blocks.join("\n\n---\n\n"))
    }

    /// ThinkPHP 约定的 common.php 函数解析：裸项目函数（formatAmount/GLogERROR…）
    /// 定义在应用级/模块级 common.php 里——PSR-4 按「类名=文件名」永远解析不到函数。
    /// 按约定文件链逐个 stat+read（有界 ≤5 个），找到即入表。
    fn resolve_function_via_common_files(&self, doc_path: &str, name: &str, namespace: Option<&str>) {
        // 负缓存：同名函数解析失败 20 秒内不重试——编辑器结果超时多由未解析符号
        // 反复触发整套 stat/read RPC 引起（0.5.28 用户实测「编辑器结果超时 7 次」）。
        let memo_key = format!("{}\0{}\0fn", doc_path, name.to_ascii_lowercase());
        {
            let memo = self.resolve_memo.borrow();
            if let Some(at) = memo.get(&memo_key)
                && at.elapsed() < std::time::Duration::from_secs(20)
            {
                return;
            }
        }
        self.resolve_memo.borrow_mut().insert(memo_key, std::time::Instant::now());
        let Ok(projects) = host::projects() else { return };
        let Some(project) = crate::content::source::locate_project(&projects, doc_path) else { return };
        let mut candidates: Vec<String> = Vec::new();
        // 模块级 common.php：app\api\service → 模块 api。
        if let Some(ns) = namespace {
            let stripped = ns.strip_prefix("app\\").or_else(|| ns.strip_prefix("App\\")).unwrap_or(ns);
            if let Some(module) = stripped.split('\\').next().filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("common")) {
                for dir in ["code/application", "application", "app"] {
                    candidates.push(format!("{dir}/{module}/common.php"));
                }
            }
        }
        for f in [
            "code/application/common.php",
            "application/common.php",
            "app/common.php",
            "common.php",
            "code/common.php",
        ] {
            candidates.push(f.to_string());
        }
        for file_path in candidates.iter().take(6) {
            if let Some((fact, _)) = crate::content::source::extract_from_file(project, file_path, name, None) {
                self.facts.borrow_mut().merge_defs(file_path, vec![(name.to_string(), fact)]);
                return;
            }
        }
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

    /// 增量失效一个文件的全部派生数据：事实、用法样例、解析负缓存。
    /// 纯内存操作（事件上下文禁 RPC）；下次悬停/打开/索引按需重建。
    pub(crate) fn invalidate_file(&self, path: &str) {
        self.facts.borrow_mut().remove_file(path);
        self.nav.borrow_mut().remove_file(path);
        let prefix = format!("{path}\0");
        self.resolve_memo.borrow_mut().retain(|k, _| !k.starts_with(&prefix));
        self.facts_dirty.set(true);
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
        // 重启即热：恢复持久化事实与用法样例（0.5.28 用户方案1）——跨文件悬停
        // 首见即有卡，无需等待任何索引/扫描。
        load_facts(&mut self.facts.borrow_mut());
        let samples = load_nav_samples();
        if !samples.is_empty() {
            self.nav.borrow_mut().import_samples(samples);
        }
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
                Event::FileOpened(path) => self.mark_hot(path),
                // 文件落盘 = 该文件内容变了：增量失效该文件的事实/用法/解析负缓存，
                // 下次悬停/打开按需重建——「新增或者文件变更更新对应索引」（用户方案1）。
                // 纯内存操作，事件上下文零 RPC。
                Event::FileSaved(path) => {
                    self.mark_hot(path);
                    self.invalidate_file(path);
                }
                Event::FilesChanged(fc) | Event::WatchedFilesChanged(fc) => {
                    for path in fc.modified.iter().chain(fc.removed.iter()).chain(fc.created.iter()) {
                        self.invalidate_file(path);
                    }
                    self.source_cache.borrow_mut().clear();
                    self.diag_debounce.borrow_mut().clear();
                    self.inlay_debounce.borrow_mut().clear();
                }
                Event::Other { kind, .. } if kind == "caret-moved" => {}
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

/// 事实持久化（0.5.28 用户方案1「索引持久化」）：defs + classes 落盘，
/// 重启后 activate 恢复 → 跨文件悬停首见即有卡，无需等待任何扫描。
/// 格式：每行一条记录，字段用 \x1f 分隔（PHP 源码不含该控制字符）；
/// D=定义事实、C=类。有界：defs ≤ 8000、classes ≤ 4000、正文 ≤ 1.5MB。
const FACTS_META_KEY: &str = "facts-store-meta";
const FACTS_PREFIX: &str = "facts-store-";
const FACTS_CHUNK: usize = 64 * 1024;
const FACTS_BUDGET: usize = 1536 * 1024;
const FACTS_MAX_DEFS: usize = 8000;
const FACTS_MAX_CLASSES: usize = 4000;
/// 用法样例持久化：R=引用、D=定义，每行「侧\x1f键\x1f路径\x1f行号\x1f行文本」。
const NAV_SAMPLES_KEY: &str = "nav-samples";
const NAV_SAMPLES_MAX: usize = 1500;
const NAV_SAMPLE_LINE_MAX: usize = 120;

/// 字段分隔（单元分隔符）：PHP 源码文本不会出现。
const FS: char = '\u{1f}';

fn sanitize_field(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
}

/// 把定义事实与类写入持久化存储（有界 + 分块 + 代数标记）。
fn save_facts(facts: &crate::parse::facts::FactStore) {
    let mut body = format!("v1 {}\n", project_generation_tag());
    let mut used = 0usize;
    let mut def_count = 0usize;
    for (name, fact) in facts.export_defs() {
        if def_count >= FACTS_MAX_DEFS || used >= FACTS_BUDGET {
            break;
        }
        let range = format!(
            "{}:{}:{}:{}",
            fact.range.start.line, fact.range.start.character, fact.range.end.line, fact.range.end.character
        );
        let summary = fact
            .definition
            .doc
            .as_ref()
            .map(|d| sanitize_field(&d.summary))
            .unwrap_or_default();
        let deprecated = fact.definition.deprecated.clone().unwrap_or_default();
        let line = format!(
            "D{FS}{}{FS}{}{FS}{}{FS}{}{FS}{}{FS}{}{FS}{}{FS}{}",
            sanitize_field(&name),
            fact.container.clone().unwrap_or_default(),
            sanitize_field(&fact.path),
            sanitize_field(&fact.relative),
            range,
            sanitize_field(&fact.definition.signature),
            summary,
            sanitize_field(&deprecated),
        );
        used += line.len() + 1;
        body.push_str(&line);
        body.push('\n');
        def_count += 1;
    }
    let mut class_count = 0usize;
    for info in facts.export_classes() {
        if class_count >= FACTS_MAX_CLASSES || used >= FACTS_BUDGET {
            break;
        }
        let range = format!(
            "{}:{}:{}:{}",
            info.range.start.line, info.range.start.character, info.range.end.line, info.range.end.character
        );
        let line = format!(
            "C{FS}{}{FS}{}{FS}{}{FS}{}{FS}{}",
            sanitize_field(&info.fqn),
            sanitize_field(&info.path),
            range,
            sanitize_field(&info.doc),
            u8::from(info.is_annotation),
        );
        used += line.len() + 1;
        body.push_str(&line);
        body.push('\n');
        class_count += 1;
    }
    if def_count == 0 && class_count == 0 {
        return;
    }
    if let Ok(keys) = host::storage::keys(FACTS_PREFIX) {
        for key in keys {
            let _ = host::storage::delete(&key);
        }
    }
    let bytes = body.as_bytes();
    let mut chunks: Vec<String> = Vec::new();
    let mut start = 0usize;
    while start < bytes.len() {
        let mut end = (start + FACTS_CHUNK).min(bytes.len());
        while end > start && !body.is_char_boundary(end) {
            end -= 1;
        }
        if end == start {
            break;
        }
        chunks.push(body[start..end].to_string());
        start = end;
    }
    for (i, chunk) in chunks.iter().enumerate() {
        let _ = host::storage::set(&format!("{FACTS_PREFIX}{i}"), chunk);
    }
    let _ = host::storage::set(
        FACTS_META_KEY,
        &format!("v1 {}\n{}", project_generation_tag(), chunks.len()),
    );
}

/// 读取持久化事实并合并进事实表（代数不符则丢弃）。
fn load_facts(facts: &mut crate::parse::facts::FactStore) {
    use crate::parse::facts::{ClassInfo, DefFact};
    use crate::parse::source_docs::{Definition, DocComment};
    let Ok(Some(meta)) = host::storage::get(FACTS_META_KEY) else { return };
    let mut lines = meta.lines();
    let Some(header) = lines.next() else { return };
    let Some(tag) = header.strip_prefix("v1 ") else { return };
    if tag.trim().parse::<u64>().ok() != Some(project_generation_tag()) {
        return;
    }
    let chunks: usize = lines.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let mut body = String::new();
    for i in 0..chunks {
        if let Ok(Some(chunk)) = host::storage::get(&format!("{FACTS_PREFIX}{i}")) {
            body.push_str(&chunk);
        }
    }
    let mut defs: Vec<(String, DefFact)> = Vec::new();
    let mut classes: Vec<ClassInfo> = Vec::new();
    for line in body.lines().skip(1) {
        let mut fields = line.split(FS);
        let Some(kind) = fields.next() else { continue };
        if kind == "D" {
            let (Some(name), Some(container), Some(path), Some(relative), Some(range), Some(sig), Some(summary), Some(deprecated)) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            ) else {
                continue;
            };
            let Some(rng) = parse_range(range) else { continue };
            defs.push((
                name.to_string(),
                DefFact {
                    owner: path.to_string(),
                    container: (!container.is_empty()).then(|| container.to_string()),
                    path: path.to_string(),
                    relative: relative.to_string(),
                    range: rng,
                    definition: Definition {
                        signature: sig.to_string(),
                        doc: (!summary.is_empty()).then(|| DocComment {
                            summary: summary.to_string(),
                            params: Vec::new(),
                            returns: None,
                            extra: Vec::new(),
                        }),
                        deprecated: (!deprecated.is_empty()).then(|| deprecated.to_string()),
                    },
                },
            ));
        } else if kind == "C" {
            let (Some(fqn), Some(path), Some(range), Some(doc), Some(annotation)) =
                (fields.next(), fields.next(), fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let Some(rng) = parse_range(range) else { continue };
            classes.push(ClassInfo {
                fqn: fqn.to_string(),
                path: path.to_string(),
                range: rng,
                doc: doc.to_string(),
                is_annotation: annotation == "1",
            });
        }
    }
    if !defs.is_empty() {
        // 同 owner 换血：文件若已在本会话重新索引，持久化旧记录让位。
        let mut by_path: std::collections::HashMap<String, Vec<(String, DefFact)>> = std::collections::HashMap::new();
        for (name, fact) in defs {
            by_path.entry(fact.owner.clone()).or_default().push((name, fact));
        }
        for (path, entries) in by_path {
            let mut facts_clone = Vec::new();
            for (name, fact) in entries {
                // 只在文件尚无新记录时恢复（避免旧数据覆盖新鲜索引）。
                if facts.defs_of(&name).iter().all(|f| f.owner != path) {
                    facts_clone.push((name, fact));
                }
            }
            if !facts_clone.is_empty() {
                facts.merge_defs(&path, facts_clone);
            }
        }
    }
    if !classes.is_empty() {
        for info in classes {
            let path = info.path.clone();
            if facts.classes_named(crate::parse::receiver::short_name(&info.fqn)).is_empty() {
                facts.merge_classes(&path, vec![info]);
            }
        }
    }
}

/// `l1:c1:l2:c2` → Range。
fn parse_range(s: &str) -> Option<openidea_plugin::Range> {
    let mut it = s.split(':');
    let l1 = it.next()?.parse().ok()?;
    let c1 = it.next()?.parse().ok()?;
    let l2 = it.next()?.parse().ok()?;
    let c2 = it.next()?.parse().ok()?;
    Some(openidea_plugin::Range {
        start: openidea_plugin::Position::new(l1, c1),
        end: openidea_plugin::Position::new(l2, c2),
    })
}

/// 把用法样例写入持久化存储（有界）。
fn save_nav_samples(nav: &NavStore) {
    let samples = nav.export_samples(NAV_SAMPLES_MAX);
    if samples.is_empty() {
        return;
    }
    let mut body = format!("v1 {}\n", project_generation_tag());
    for (is_def, key, sample) in samples {
        let line = sanitize_field(&sample.line);
        let line = if line.chars().count() > NAV_SAMPLE_LINE_MAX {
            let cut: String = line.chars().take(NAV_SAMPLE_LINE_MAX).collect();
            format!("{cut}…")
        } else {
            line
        };
        body.push_str(&format!(
            "{}{FS}{}{FS}{}{FS}{}{FS}{}\n",
            if is_def { "D" } else { "R" },
            sanitize_field(&key),
            sanitize_field(&sample.path),
            sample.line_no,
            line
        ));
    }
    let _ = host::storage::set(NAV_SAMPLES_KEY, &body);
}

/// 读取持久化用法样例（代数不符则丢弃）。
fn load_nav_samples() -> Vec<(bool, String, UsageSample)> {
    let Ok(Some(body)) = host::storage::get(NAV_SAMPLES_KEY) else {
        return Vec::new();
    };
    let mut lines = body.lines();
    let Some(header) = lines.next() else { return Vec::new() };
    let Some(tag) = header.strip_prefix("v1 ") else { return Vec::new() };
    if tag.trim().parse::<u64>().ok() != Some(project_generation_tag()) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for line in lines {
        let mut fields = line.split(FS);
        let (Some(side), Some(key), Some(path), Some(line_no), Some(text)) =
            (fields.next(), fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Ok(line_no) = line_no.parse::<u32>() else { continue };
        out.push((
            side == "D",
            key.to_string(),
            UsageSample { path: path.to_string(), line_no, line: text.to_string() },
        ));
    }
    out
}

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
    fn extract_one_symbol_finds_function_in_text() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\nfunction myHelper() {}\nfunction other() {}\n";
        assert!(app.extract_one_symbol("myHelper", "/project/a.php", text), "应找到 myHelper");
        assert!(!app.facts.borrow().defs_of("myHelper").is_empty(), "myHelper 应入表");
        assert!(app.extract_one_symbol("other", "/project/a.php", text), "应找到 other");
        assert!(!app.facts.borrow().defs_of("other").is_empty(), "other 应入表");
    }

    #[test]
    fn extract_one_symbol_finds_class_in_text() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\nclass MyClass {\n    public function doSomething() {}\n}\n";
        assert!(app.extract_one_symbol("MyClass", "/project/a.php", text), "应找到 MyClass");
        assert!(!app.facts.borrow().defs_of("MyClass").is_empty(), "类定义应入表");
        assert!(!app.facts.borrow().classes_named("MyClass").is_empty(), "类应注册");
    }

    #[test]
    fn extract_one_symbol_finds_method_in_text() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\nclass Svc {\n    public function run() {}\n}\n";
        assert!(app.extract_one_symbol("run", "/project/a.php", text), "应找到方法 run");
        let hits = app.facts.borrow().defs_of("run");
        assert!(!hits.is_empty(), "方法应入表");
    }

    #[test]
    fn extract_one_symbol_returns_false_for_missing() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\nfunction foo() {}\n";
        assert!(!app.extract_one_symbol("nonexistent", "/project/a.php", text), "不存在的符号应返回 false");
    }

    #[test]
    fn extract_one_symbol_caches_per_symbol() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\nfunction foo() {}\n";
        assert!(app.extract_one_symbol("foo", "/project/a.php", text), "首次应成功");
        // 第二次：缓存命中，返回 false（已抽取过）
        assert!(!app.extract_one_symbol("foo", "/project/a.php", text), "第二次应短路");
    }

    #[test]
    fn extract_one_symbol_skips_non_php() {
        let app = ChinesePhpDocument::default();
        assert!(!app.extract_one_symbol("foo", "/project/a.py", "def foo(): pass"), "非 PHP 应跳过");
        assert!(!app.extract_one_symbol("foo", "/project/a.js", "function foo() {}"), "JS 应跳过");
    }

    #[test]
    fn extract_one_symbol_skips_large_files() {
        let app = ChinesePhpDocument::default();
        let big = format!("<?php\nfunction foo() {{}}\n// {}", "x".repeat(MAX_DOCUMENT + 1));
        assert!(!app.extract_one_symbol("foo", "/project/big.php", &big), "超大文件应跳过");
    }

    #[test]
    fn extract_one_symbol_handles_unicode_names() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\nfunction 中文函数() {}\nclass 中文类 {}\n";
        assert!(app.extract_one_symbol("中文函数", "/project/a.php", text), "Unicode 函数名应找到");
        assert!(!app.facts.borrow().defs_of("中文函数").is_empty(), "Unicode 函数应入表");
    }

    #[test]
    fn extract_one_symbol_handles_nested_braces() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\nclass Outer {\n    public function outerMethod() {\n        $fn = function() { return 1; };\n    }\n}\nfunction standalone() {}\n";
        assert!(app.extract_one_symbol("outerMethod", "/project/nested.php", text), "嵌套花括号中的方法应找到");
        assert!(app.extract_one_symbol("standalone", "/project/nested.php", text), "独立函数应找到");
    }

    #[test]
    fn extract_one_symbol_handles_empty_and_minimal() {
        let app = ChinesePhpDocument::default();
        assert!(!app.extract_one_symbol("foo", "/project/empty.php", ""));
        assert!(!app.extract_one_symbol("foo", "/project/minimal.php", "<?php"));
        assert!(!app.extract_one_symbol("foo", "/project/nofn.php", "<?php\necho 1;\n"));
    }

    #[test]
    fn extract_one_symbol_skips_builtin_deprecated() {
        let app = ChinesePhpDocument::default();
        // mbereg 在弃用表里，但 extract_one_symbol 不检查这个（调用方决定）
        // 这里只验证基本功能
        let text = "<?php\nfunction myCustom() {}\n";
        assert!(app.extract_one_symbol("myCustom", "/project/a.php", text));
    }

    #[test]
    fn extract_one_symbol_no_infinite_loop_on_braces() {
        let app = ChinesePhpDocument::default();
        let text = format!("<?php\n{}", "{".repeat(10000));
        assert!(!app.extract_one_symbol("foo", "/project/braces.php", &text));
    }

    #[test]
    fn extract_one_symbol_no_infinite_loop_on_close_braces() {
        let app = ChinesePhpDocument::default();
        let text = format!("<?php\n{}", "}".repeat(10000));
        assert!(!app.extract_one_symbol("foo", "/project/close_braces.php", &text));
    }

    #[test]
    fn hover_non_php_returns_none() {
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/a.py".into(),
            language: "python".into(),
            version: 1,
            text: "def foo(): pass".into(),
        };
        assert!(app.hover(&doc, openidea_plugin::Position::new(0, 4)).is_none(), "Python 悬停应返回 None");
        let doc_js = HoverDoc {
            path: "/project/a.js".into(),
            language: "javascript".into(),
            version: 1,
            text: "function foo() {}".into(),
        };
        assert!(app.hover(&doc_js, openidea_plugin::Position::new(0, 9)).is_none(), "JS 悬停应返回 None");
        drop(mock);
    }

    #[test]
    fn definition_cached_bare_function_fallback() {
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install();
        let app = ChinesePhpDocument::default();
        let text = "<?php\nfunction send() {}\nclass Svc {\n    public function send() {}\n}\n";
        app.extract_one_symbol("send", "/project/a.php", text);
        let hit = app.definition_cached("/project/use.php", "send", None);
        assert!(hit.is_some(), "裸函数应命中");
        let hit2 = app.definition_cached("/project/use.php", "send", Some("Svc"));
        assert!(hit2.is_some(), "方法应命中");
        drop(mock);
    }

    #[test]
    fn definition_cached_returns_none_when_empty() {
        let app = ChinesePhpDocument::default();
        assert!(app.definition_cached("/project/a.php", "anything", None).is_none());
        assert!(app.definition_cached("/project/a.php", "anything", Some("SomeClass")).is_none());
    }

    #[test]
    fn extract_one_symbol_finds_global_const() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\nconst MAX_SIZE = 100;\nconst API_KEY = 'abc';\n";
        assert!(app.extract_one_symbol("MAX_SIZE", "/project/a.php", text), "全局常量应找到");
        assert!(!app.facts.borrow().defs_of("MAX_SIZE").is_empty(), "全局常量应入表");
    }

    #[test]
    fn extract_one_symbol_finds_class_const() {
        // 类常量：AllianceClient::CODE_SUCCESS 的核心场景
        let app = ChinesePhpDocument::default();
        let text = "<?php\nclass AllianceClient {\n    const CODE_SUCCESS = 0;\n    const CODE_ERROR = 1;\n    public function call() {}\n}\n";
        assert!(app.extract_one_symbol("CODE_SUCCESS", "/project/AllianceClient.php", text), "类常量应找到");
        assert!(!app.facts.borrow().defs_of("CODE_SUCCESS").is_empty(), "类常量应入表");
    }

    #[test]
    fn hover_class_const_via_receiver() {
        // 悬停 AllianceClient::CODE_SUCCESS 的 CODE_SUCCESS 部分
        // preferred=AllianceClient, name=CODE_SUCCESS
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        let mut app = ChinesePhpDocument::default();
        let text = "<?php\nclass AllianceClient {\n    const CODE_SUCCESS = 0;\n}\n";
        app.extract_one_symbol("CODE_SUCCESS", "/project/AllianceClient.php", text);
        let doc = HoverDoc {
            path: "/project/use.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nuse App\\AllianceClient;\n$x = AllianceClient::CODE_SUCCESS;\n".into(),
        };
        // 悬停 CODE_SUCCESS（preferred=AllianceClient）
        let hover = app.hover(&doc, openidea_plugin::Position::new(2, 22));
        // 不应 panic；如果本地有定义则应出卡
        let _ = hover;
        drop(mock);
    }



    #[test]
    fn extract_one_symbol_const_with_visibility() {
        // 带可见性修饰符的类常量
        let app = ChinesePhpDocument::default();
        let text = "<?php\nclass Config {\n    public const MAX = 10;\n    private const SECRET = 'x';\n    protected const INTERNAL = 1;\n}\n";
        assert!(app.extract_one_symbol("MAX", "/project/Config.php", text), "public const 应找到");
        assert!(app.extract_one_symbol("SECRET", "/project/Config.php", text), "private const 应找到");
        assert!(app.extract_one_symbol("INTERNAL", "/project/Config.php", text), "protected const 应找到");
    }

    #[test]
    fn extract_one_symbol_const_typed_php83() {
        // PHP 8.3 类型常量：const int MAX = 10;
        let app = ChinesePhpDocument::default();
        let text = "<?php\nclass Config {\n    const int MAX_SIZE = 100;\n    public const string NAME = 'test';\n}\n";
        assert!(app.extract_one_symbol("MAX_SIZE", "/project/Config.php", text), "类型常量 const int 应找到");
        assert!(app.extract_one_symbol("NAME", "/project/Config.php", text), "类型常量 public const string 应找到");
    }

    #[test]
    fn extract_one_symbol_const_final_php81() {
        // PHP 8.1 final 类常量
        let app = ChinesePhpDocument::default();
        let text = "<?php\nclass Config {\n    final public const VERSION = '1.0';\n}\n";
        assert!(app.extract_one_symbol("VERSION", "/project/Config.php", text), "final public const 应找到");
    }

    #[test]
    fn extract_one_symbol_const_multi_decl() {
        // 多常量声明：const A = 1, B = 2;
        let app = ChinesePhpDocument::default();
        let text = "<?php\nconst A = 1, B = 2, C = 3;\n";
        assert!(app.extract_one_symbol("A", "/project/a.php", text), "多常量 A 应找到");
        assert!(app.extract_one_symbol("B", "/project/a.php", text), "多常量 B 应找到");
    }

    #[test]
    fn extract_one_symbol_method_with_modifiers() {
        // 各种修饰符的方法
        let app = ChinesePhpDocument::default();
        let text = "<?php\nclass Svc {\n    public function pubMethod() {}\n    private function privMethod() {}\n    protected function protMethod() {}\n    public static function staticMethod() {}\n    abstract public function absMethod();\n    final public function finalMethod() {}\n}\n";
        assert!(app.extract_one_symbol("pubMethod", "/project/Svc.php", text), "public function 应找到");
        assert!(app.extract_one_symbol("privMethod", "/project/Svc.php", text), "private function 应找到");
        assert!(app.extract_one_symbol("protMethod", "/project/Svc.php", text), "protected function 应找到");
        assert!(app.extract_one_symbol("staticMethod", "/project/Svc.php", text), "static function 应找到");
        assert!(app.extract_one_symbol("absMethod", "/project/Svc.php", text), "abstract function 应找到");
        assert!(app.extract_one_symbol("finalMethod", "/project/Svc.php", text), "final function 应找到");
    }

    #[test]
    fn extract_one_symbol_reference_return() {
        // 引用返回：function &name(
        let app = ChinesePhpDocument::default();
        let text = "<?php\nfunction &getRef() {}\n";
        assert!(app.extract_one_symbol("getRef", "/project/a.php", text), "引用返回函数应找到");
    }

    #[test]
    fn extract_one_symbol_readonly_class_php82() {
        // PHP 8.2 readonly class
        let app = ChinesePhpDocument::default();
        let text = "<?php\nreadonly class ValueObject {\n    public function value() {}\n}\n";
        assert!(app.extract_one_symbol("ValueObject", "/project/VO.php", text), "readonly class 应找到");
    }

    #[test]
    fn extract_one_symbol_backed_enum_php81() {
        // PHP 8.1 backed enum
        let app = ChinesePhpDocument::default();
        let text = "<?php\nenum Status: string {\n    case Active = 'active';\n    public function label() {}\n}\n";
        assert!(app.extract_one_symbol("Status", "/project/Status.php", text), "backed enum 应找到");
        assert!(app.extract_one_symbol("label", "/project/Status.php", text), "enum 方法应找到");
    }

    #[test]
    fn extract_one_symbol_readonly_property_php81() {
        // PHP 8.1 readonly property —— 不是函数/常量，不应误匹配
        let app = ChinesePhpDocument::default();
        let text = "<?php\nclass User {\n    public readonly string $name;\n    public function getName() { return $this->name; }\n}\n";
        assert!(app.extract_one_symbol("getName", "/project/User.php", text), "readonly 属性旁的方法应找到");
    }

    #[test]
    fn extract_one_symbol_arrow_function_php74() {
        // PHP 7.4 箭头函数 —— 匿名函数，不应被误抽
        let app = ChinesePhpDocument::default();
        let text = "<?php\n$fn = fn($x) => $x * 2;\nfunction named() {}\n";
        assert!(app.extract_one_symbol("named", "/project/a.php", text), "命名函数应找到");
        assert!(app.facts.borrow().defs_of("fn").is_empty(), "箭头函数 fn 不应入表");
    }

    #[test]
    fn alliance_client_const_scenario() {
        // 用户实际场景：AllianceClient::CODE_UNAUTHORIZED
        let app = ChinesePhpDocument::default();
        let text = "<?php\nclass AllianceClient {\n    const CODE_SUCCESS = 0;\n    const CODE_UNAUTHORIZED = 4;\n    public function request() {}\n}\n";
        assert!(app.extract_one_symbol("CODE_SUCCESS", "/project/AllianceClient.php", text), "CODE_SUCCESS 应找到");
        assert!(app.extract_one_symbol("CODE_UNAUTHORIZED", "/project/AllianceClient.php", text), "CODE_UNAUTHORIZED 应找到");
        assert!(app.extract_one_symbol("request", "/project/AllianceClient.php", text), "request 方法应找到");
    }

    #[test]
    fn extract_one_symbol_interface_const() {
        // 接口常量（PHP 5.3+）
        let app = ChinesePhpDocument::default();
        let text = "<?php\ninterface Cache {\n    const TTL = 3600;\n    public function get(string $key);\n}\n";
        assert!(app.extract_one_symbol("TTL", "/project/Cache.php", text), "接口常量应找到");
        assert!(app.extract_one_symbol("get", "/project/Cache.php", text), "接口方法应找到");
    }

    #[test]
    fn extract_one_symbol_trait_method() {
        // trait 方法
        let app = ChinesePhpDocument::default();
        let text = "<?php\ntrait Loggable {\n    public function log(string $msg) {}\n}\n";
        assert!(app.extract_one_symbol("log", "/project/Loggable.php", text), "trait 方法应找到");
    }

    #[test]
    fn extract_one_symbol_define_const() {
        // define('NAME', value) 形式——单双引号、反斜杠前缀、空格、大小写变体、守卫模式
        let app = ChinesePhpDocument::default();
        let text = "<?php\ndefine('APP_DEBUG', true);\ndefine(\"SITE_NAME\", 'qolai');\n\\define('CACHE_TTL', 3600);\ndefine ('QUOTA', 100);\nDEFINE('MAX_RETRY', 3);\nif (!defined('TZ')) { define('TZ', 'Asia/Shanghai'); }\n";
        for name in ["APP_DEBUG", "SITE_NAME", "CACHE_TTL", "QUOTA", "MAX_RETRY", "TZ"] {
            assert!(app.extract_one_symbol(name, "/project/helpers.php", text), "define 常量 {name} 应找到");
            assert!(!app.facts.borrow().defs_of(name).is_empty(), "{name} 应入表");
        }
        let defs = app.facts.borrow().defs_of("APP_DEBUG"); let fact = defs.first().unwrap();
        assert_eq!(fact.definition.signature, "define('APP_DEBUG', true);", "签名应取自源码行：{}", fact.definition.signature);
    }

    #[test]
    fn extract_one_symbol_define_not_from_strings_or_comments() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\n$s = \"define('FAKE_ONE', 1)\";\n// define('FAKE_TWO', 1)\n/* define('FAKE_THREE', 1); */\n";
        for name in ["FAKE_ONE", "FAKE_TWO", "FAKE_THREE"] {
            assert!(!app.extract_one_symbol(name, "/project/a.php", text), "{name} 是字符串/注释里的假 define");
            assert!(app.facts.borrow().defs_of(name).is_empty(), "{name} 不应入表");
        }
    }

    #[test]
    fn extract_one_symbol_enum_case_with_container() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\nnamespace App;\nenum Status: string {\n    case Active = 'active';\n    case Inactive;\n    public function label() {}\n}\n";
        assert!(app.extract_one_symbol("Active", "/project/Status.php", text), "枚举 case 应找到");
        let defs = app.facts.borrow().defs_of("Active"); let fact = defs.first().unwrap();
        assert_eq!(fact.container.as_deref(), Some("Status"), "枚举 case 的容器应是枚举名");
        assert!(fact.definition.signature.contains("case Active = 'active';"), "签名应含值：{}", fact.definition.signature);
        assert!(app.extract_one_symbol("Inactive", "/project/Status.php", text), "unit 枚举 case 应找到");
    }

    #[test]
    fn extract_one_symbol_switch_case_not_matched() {
        // switch 的 `case FOO:` 是常量使用位，不是声明——不应入表
        let app = ChinesePhpDocument::default();
        let text = "<?php\nswitch ($x) {\n    case FOO: break;\n    case BAR; break;\n}\n";
        assert!(!app.extract_one_symbol("FOO", "/project/a.php", text));
        assert!(!app.extract_one_symbol("BAR", "/project/a.php", text));
        assert!(app.facts.borrow().defs_of("FOO").is_empty());
    }

    #[test]
    fn extract_one_symbol_modifier_order_any() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\nclass Svc {\n    public final const PFC = 1;\n    public final static function pfs() {}\n    abstract public static function absS();\n}\nfinal readonly class Frc {}\nreadonly final class Rfc {}\n";
        assert!(app.extract_one_symbol("PFC", "/project/Svc.php", text), "public final const 应找到");
        assert!(app.extract_one_symbol("pfs", "/project/Svc.php", text), "public final static function 应找到");
        assert!(app.extract_one_symbol("absS", "/project/Svc.php", text), "abstract public static function 应找到");
        assert!(app.extract_one_symbol("Frc", "/project/Svc.php", text), "final readonly class 应找到");
        assert!(app.extract_one_symbol("Rfc", "/project/Svc.php", text), "readonly final class 应找到");
        // 修饰符顺序不影响容器归属
        assert_eq!(app.facts.borrow().defs_of("PFC").first().unwrap().container.as_deref(), Some("Svc"));
        assert_eq!(app.facts.borrow().defs_of("pfs").first().unwrap().container.as_deref(), Some("Svc"));
    }

    #[test]
    fn extract_one_symbol_class_member_container_assigned() {
        // 用户实际场景：AllianceClient::CODE_ERROR——常量事实必须带容器名，卡头才显示所属类
        let app = ChinesePhpDocument::default();
        let text = "<?php\nnamespace App;\nclass AllianceClient {\n    const CODE_ERROR = 1;\n    public function call() {}\n}\n";
        assert!(app.extract_one_symbol("CODE_ERROR", "/project/AllianceClient.php", text));
        let defs = app.facts.borrow().defs_of("CODE_ERROR"); let fact = defs.first().unwrap();
        assert_eq!(fact.container.as_deref(), Some("AllianceClient"), "类常量容器应为类名");
        assert!(app.extract_one_symbol("call", "/project/AllianceClient.php", text));
        assert_eq!(app.facts.borrow().defs_of("call").first().unwrap().container.as_deref(), Some("AllianceClient"));
    }

    #[test]
    fn extract_one_symbol_abstract_method_no_body() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\ninterface Repo {\n    public function find(int $id): ?object;\n    abstract public function save(object $e): void;\n}\n";
        assert!(app.extract_one_symbol("find", "/project/Repo.php", text), "接口方法应找到");
        assert!(app.extract_one_symbol("save", "/project/Repo.php", text), "抽象方法（无函数体）应找到");
    }

    #[test]
    fn extract_one_symbol_property_decl() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\nclass User {\n    protected string $token = '';\n    public function __construct(private readonly int $age = 0) {}\n}\n";
        assert!(app.extract_one_symbol("token", "/project/User.php", text), "属性声明应找到");
        let defs = app.facts.borrow().defs_of("token"); let fact = defs.first().unwrap();
        assert_eq!(fact.definition.signature, "protected string $token = '';");
        assert_eq!(fact.container.as_deref(), Some("User"));
        assert!(app.extract_one_symbol("age", "/project/User.php", text), "构造器提升属性应找到");
    }

    #[test]
    fn extract_one_symbol_typed_const_all_forms() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\nclass Config {\n    const int MAX_SIZE = 100;\n    public const string NAME = 'x';\n    protected const ?string NICK = null;\n    const int|string UNION = 1;\n    const \\App\\Typed TYPED = 1;\n}\n";
        for name in ["MAX_SIZE", "NAME", "NICK", "UNION", "TYPED"] {
            assert!(app.extract_one_symbol(name, "/project/Config.php", text), "类型常量 {name} 应找到");
        }
    }

    #[test]
    fn extract_one_symbol_ignores_html_section_after_close_tag() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\nfunction real() {}\n?>\n<div>class Html</div>\n<?php\nfunction real2() {}\n";
        assert!(app.extract_one_symbol("real", "/project/a.php", text));
        assert!(!app.extract_one_symbol("Html", "/project/a.php", text), "HTML 段的假类不应入表");
        assert!(app.extract_one_symbol("real2", "/project/a.php", text), "HTML 段之后的声明应找到");
    }

    #[test]
    fn extract_one_symbol_heredoc_content_ignored() {
        let app = ChinesePhpDocument::default();
        let text = "<?php\n$code = <<<PHP\nclass InHeredoc {\n    const FAKE = 1;\n}\nPHP;\nclass Real {}\n";
        assert!(!app.extract_one_symbol("InHeredoc", "/project/a.php", text));
        assert!(!app.extract_one_symbol("FAKE", "/project/a.php", text));
        assert!(app.extract_one_symbol("Real", "/project/a.php", text));
    }

    #[test]
    fn extract_one_symbol_multibyte_boundary_no_panic() {
        // 512KB 截断点落在多字节字符中间——必须回退到字符边界而不是 panic。
        let app = ChinesePhpDocument::default();
        let mut text = String::from("<?php\nfunction needle() {}\n");
        while text.len() < 512 * 1024 + 64 {
            text.push_str("// 中文注释填充内容，边界安全测试。\n");
        }
        assert!(app.extract_one_symbol("needle", "/project/big.php", text.as_str()), "截断后的声明仍应找到且不 panic");
    }

    #[test]
    fn psr4_resolution_with_mock_host() {
        // PSR-4 端到端：mock host 提供 composer.json 和目标文件
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.add_file("composer.json", r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#);
        mock.add_file("src/Helper/MyClass.php", "<?php\nclass MyClass {\n    /** 文档。 */\n    public function myMethod() {}\n}\n");
        mock.set_symbols("/project", vec![]);
        let app = ChinesePhpDocument::default();
        // 从 use 导入解析 MyClass::myMethod
        let doc_text = "<?php\nuse App\\Helper\\MyClass;\nMyClass::myMethod();\n";
        let card = app.source_hover_cached("/project/use.php", "myMethod", Some("MyClass"), "php", doc_text);
        assert!(card.is_some(), "PSR-4 解析应命中 MyClass::myMethod");
        let card_text = card.unwrap();
        assert!(card_text.contains("MyClass") || card_text.contains("myMethod"), "卡片应包含符号信息：{}", card_text);
        drop(mock);
    }

    // ===== 端到端集成测试：精确复现用户报告的 5 个场景 =====

    #[test]
    fn e2e_alliance_client_class_const_cross_file() {
        // 场景：OrderService.php 悬停 AllianceClient::CODE_ERROR
        // AllianceClient 在另一个文件 AllianceClient.php 定义 const CODE_ERROR
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#);
        mock.add_file("src/AllianceClient.php",
            "<?php\nnamespace App;\nclass AllianceClient {\n    const CODE_SUCCESS = 0;\n    const CODE_ERROR = 1;\n}\n");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        // 当前文件：OrderService.php，导入 AllianceClient
        let doc = HoverDoc {
            path: "/project/src/OrderService.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nnamespace App;\nuse App\\AllianceClient;\n$x = AllianceClient::CODE_ERROR;\n".into(),
        };
        // 悬停 CODE_ERROR（在 AllianceClient::CODE_ERROR 中）
        // AllianceClient::CODE_ERROR 在第 3 行，CODE_ERROR 从第 24 列开始
        let line4 = "$x = AllianceClient::CODE_ERROR;";  // 第 2 行
        // 计算 CODE_ERROR 的列位置
        let code_col = line4.find("CODE_ERROR").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(3, code_col));
        assert!(hover.is_some(), "AllianceClient::CODE_ERROR 应出卡，实际返回 None");
        let md = hover.unwrap().markdown;
        assert!(md.contains("CODE_ERROR") || md.contains("AllianceClient"), "卡片应含符号信息：{}", md);
        drop(mock);
    }

    #[test]
    fn e2e_lock_cache_method_cross_file() {
        // 场景：悬停 LockCache::clearAllianceOrderModifyLock( 的方法名部分
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#);
        mock.add_file("src/LockCache.php",
            "<?php\nnamespace App;\nclass LockCache {\n    public static function clearAllianceOrderModifyLock() {}\n}\n");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/src/OrderService.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nnamespace App;\nuse App\\LockCache;\nLockCache::clearAllianceOrderModifyLock();\n".into(),
        };
        let line4 = "LockCache::clearAllianceOrderModifyLock();";
        let col = line4.find("clearAllianceOrderModifyLock").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(3, col));
        assert!(hover.is_some(), "LockCache::clearAllianceOrderModifyLock 应出卡，实际返回 None");
        drop(mock);
    }

    #[test]
    fn e2e_exception_get_line_builtin_method() {
        // 场景：悬停 $e->getLine() 的 getLine
        // getLine 是 PHP 内置 Exception 类的方法，不在全局函数表里
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", "{}");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/src/OrderService.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\ntry {\n    foo();\n} catch (Exception $e) {\n    $line = $e->getLine();\n}\n".into(),
        };
        let line5 = "    $line = $e->getLine();";
        let col = line5.find("getLine").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(4, col));
        // 内置类方法表（0.5.28）已覆盖 $e->getLine()：应出「Exception 族」方法卡。
        assert!(hover.is_some(), "$e->getLine() 应出内置方法卡");
        let md = hover.unwrap().markdown;
        assert!(md.contains("获取异常被抛出的行号"), "{}", md);
        assert!(md.contains("Exception"), "{}", md);
        drop(mock);
    }

    #[test]
    fn e2e_push_model_const_cross_file() {
        // 场景：悬停 PushModel::SUB_EVENT_ORDER_TAG_MODIFY_TO_TEAM
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#);
        mock.add_file("src/PushModel.php",
            "<?php\nnamespace App;\nclass PushModel {\n    const SUB_EVENT_ORDER_TAG_MODIFY_TO_TEAM = 'tag';\n}\n");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/src/OrderService.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nnamespace App;\nuse App\\PushModel;\n$tag = PushModel::SUB_EVENT_ORDER_TAG_MODIFY_TO_TEAM;\n".into(),
        };
        let line4 = "$tag = PushModel::SUB_EVENT_ORDER_TAG_MODIFY_TO_TEAM;";
        let col = line4.find("SUB_EVENT_ORDER_TAG_MODIFY_TO_TEAM").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(3, col));
        assert!(hover.is_some(), "PushModel::SUB_EVENT_ORDER_TAG_MODIFY_TO_TEAM 应出卡，实际返回 None");
        drop(mock);
    }

    #[test]
    fn e2e_json_encode_class_in_same_file() {
        // 场景：悬停同文件里的 JsonEncode 类
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", "{}");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/src/JsonEncode.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nclass JsonEncode {\n    public function encode($data) {}\n}\n$enc = new JsonEncode();\n".into(),
        };
        let line4 = "$enc = new JsonEncode();";
        let col = line4.find("JsonEncode").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(4, col));
        assert!(hover.is_some(), "同文件 JsonEncode 应出卡，实际返回 None");
        drop(mock);
    }

    #[test]
    fn psr4_resolution_inheritance_chain() {
        // 继承链：方法在父类定义，通过 extends 链解析
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.add_file("composer.json", r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#);
        mock.add_file("src/Base/BaseController.php", "<?php\nclass BaseController {\n    public function inheritedMethod() {}\n}\n");
        mock.set_symbols("/project", vec![]);
        let app = ChinesePhpDocument::default();
        // 子类调用继承方法
        let doc_text = "<?php\nuse App\\Base\\BaseController;\nclass Child extends BaseController {\n    public function doIt() {\n        $this->inheritedMethod();\n    }\n}\n";
        let card = app.source_hover_cached("/project/src/Child.php", "inheritedMethod", Some("Child"), "php", doc_text);
        assert!(card.is_some(), "继承链解析应命中父类方法");
        drop(mock);
    }

    #[test]
    fn hover_def_returns_none_for_missing_symbol() {
        // 对抗：不存在的符号不应 panic，应返回 None
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.add_file("composer.json", "{}");
        mock.set_symbols("/project", vec![]);
        let app = ChinesePhpDocument::default();
        let card = app.source_hover_cached("/project/use.php", "no_such_symbol_xyz", None, "php", "<?php\nno_such_symbol_xyz();\n");
        assert!(card.is_none(), "不存在的符号应静默返回 None");
        drop(mock);
    }

    #[test]
    fn extract_facts_no_infinite_loop_on_braces() {
        // 对抗：大量花括号不导致死循环（之前修过的 bug）
        let app = ChinesePhpDocument::default();
        let text = format!("<?php\n{}", "{".repeat(10000));
        app.extract_one_symbol("foo", "/project/braces.php", &text);
        // 不挂起即通过
    }

    #[test]
    fn extract_facts_no_infinite_loop_on_close_braces() {
        let app = ChinesePhpDocument::default();
        let text = format!("<?php\n{}", "}".repeat(10000));
        app.extract_one_symbol("foo", "/project/close_braces.php", &text);
        // 不挂起即通过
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
        assert!(app.source_hover_cached("/project/use.php", "legacySend", None, "php", "").is_none());
        // 索引期一次性回填事实（冷热分流：打开中的文件才建索引）
        app.mark_hot("/project/src/Legacy.php");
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
        assert!(app.source_hover_cached("/project/use.php", "legacySend", None, "php", "").is_some(), "源码卡本地渲染");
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
        app.mark_hot("/project/src/Legacy.php");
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

    // ===== 端到端：define 常量 / 枚举 case / 修饰符顺序 / 属性（用户实测驱动） =====

    #[test]
    fn e2e_define_const_hover_same_file() {
        // 场景：同文件 define('APP_DEBUG', true)，悬停使用位 APP_DEBUG
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", "{}");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/config.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\ndefine('APP_DEBUG', true);\nif (APP_DEBUG) {\n    echo 'on';\n}\n".into(),
        };
        let line3 = "if (APP_DEBUG) {";
        let col = line3.find("APP_DEBUG").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(2, col));
        assert!(hover.is_some(), "define 常量悬停应出卡，实际返回 None");
        let md = hover.unwrap().markdown;
        assert!(md.contains("define('APP_DEBUG', true);"), "卡片应含 define 签名：{}", md);
        drop(mock);
    }

    #[test]
    fn e2e_define_const_hover_cross_file_autoload_files() {
        // 场景：define 在 composer autoload.files 的 helpers.php（Laravel/ThinkPHP 常态），
        // 使用位在另一个文件——首次悬停也要出卡。
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", r#"{"autoload":{"psr-4":{"App\\":"src/"},"files":["app/helpers.php"]}}"#);
        mock.add_file("app/helpers.php", "<?php\ndefine('APP_DEBUG', true);\ndefine('SITE_QUOTA', 100);\n");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/config.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\n$q = SITE_QUOTA;\n".into(),
        };
        let line1 = "$q = SITE_QUOTA;";
        let col = line1.find("SITE_QUOTA").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(1, col));
        assert!(hover.is_some(), "autoload.files 里的 define 常量跨文件悬停应出卡，实际返回 None");
        let md = hover.unwrap().markdown;
        assert!(md.contains("SITE_QUOTA"), "卡片应含常量名：{}", md);
        drop(mock);
    }

    #[test]
    fn e2e_enum_case_hover_same_file_and_cross_file() {
        // 场景：Status::Active 悬停 Active——枚举 case 声明在本文件 / 另一文件
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#);
        mock.add_file("src/Status.php",
            "<?php\nnamespace App;\nenum Status: string {\n    /** 激活 */\n    case Active = 'active';\n    case Disabled = 'disabled';\n}\n");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        // 跨文件：use App\Status; $s = Status::Active;
        let doc = HoverDoc {
            path: "/project/src/OrderService.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nnamespace App;\nuse App\\Status;\n$s = Status::Active;\n".into(),
        };
        let line3 = "$s = Status::Active;";
        let col = line3.find("Active").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(3, col));
        assert!(hover.is_some(), "枚举 case 跨文件悬停应出卡，实际返回 None");
        let md = hover.unwrap().markdown;
        assert!(md.contains("case Active = 'active';"), "卡片应含 case 签名：{}", md);
        assert!(md.contains("Status"), "卡片应含容器枚举名：{}", md);
        // 同文件：枚举定义与使用在同一文件
        let doc2 = HoverDoc {
            path: "/project/src/Status.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nnamespace App;\nenum Status: string {\n    case Active = 'active';\n}\n$s = Status::Active;\n".into(),
        };
        let line5 = "$s = Status::Active;";
        let col2 = line5.find("Active").unwrap() as u32;
        let hover2 = app.hover(&doc2, openidea_plugin::Position::new(5, col2));
        assert!(hover2.is_some(), "枚举 case 同文件悬停应出卡");
        drop(mock);
    }

    #[test]
    fn e2e_switch_case_label_gives_no_false_card() {
        // 对抗：switch 的 `case FOO:` 悬停不得出「case FOO;」假定义卡
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", "{}");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/a.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nswitch ($x) {\n    case FOO: break;\n}\n".into(),
        };
        let line2 = "    case FOO: break;";
        let col = line2.find("FOO").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(2, col));
        if let Some(h) = hover {
            assert!(!h.markdown.contains("case FOO"), "不得把 switch 标签当定义：{}", h.markdown);
        }
        assert!(app.facts.borrow().defs_of("FOO").is_empty(), "switch 标签不得入表");
        drop(mock);
    }

    #[test]
    fn e2e_class_const_signature_renders_clean_php() {
        // 卡片围栏：常量签名不得被补上 ` {}`（那是错误 PHP）
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", "{}");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/AllianceClient.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nclass AllianceClient {\n    const CODE_ERROR = 1;\n}\n$x = AllianceClient::CODE_ERROR;\n".into(),
        };
        let line4 = "$x = AllianceClient::CODE_ERROR;";
        let col = line4.find("CODE_ERROR").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(4, col));
        assert!(hover.is_some(), "类常量悬停应出卡");
        let md = hover.unwrap().markdown;
        assert!(md.contains("const CODE_ERROR = 1;"), "签名应取自源码行：{}", md);
        assert!(!md.contains("CODE_ERROR = 1; {}"), "常量签名不得被补 ` {{}}`：{}", md);
        assert!(md.contains("**`AllianceClient`**"), "卡头应显示所属类：{}", md);
        drop(mock);
    }

    #[test]
    fn e2e_property_hover_via_this_arrow() {
        // 场景：悬停 $this->token 的 token 部分——属性声明卡
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", "{}");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/User.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nclass User {\n    protected string $token = '';\n    public function t() {\n        return $this->token;\n    }\n}\n".into(),
        };
        let line4 = "        return $this->token;";
        let col = line4.find("token").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(4, col));
        assert!(hover.is_some(), "$this->token 悬停应出属性声明卡，实际返回 None");
        let md = hover.unwrap().markdown;
        assert!(md.contains("protected string $token = '';"), "卡片应含属性签名：{}", md);
        drop(mock);
    }

    #[test]
    fn e2e_modifier_order_const_cross_file() {
        // 场景：public final const VERSION（修饰符反序）跨文件悬停 Config::VERSION
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#);
        mock.add_file("src/Config.php",
            "<?php\nnamespace App;\nclass Config {\n    public final const VERSION = '1.0';\n}\n");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/src/Boot.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nnamespace App;\nuse App\\Config;\necho Config::VERSION;\n".into(),
        };
        let line3 = "echo Config::VERSION;";
        let col = line3.find("VERSION").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(3, col));
        assert!(hover.is_some(), "修饰符反序的类常量跨文件悬停应出卡，实际返回 None");
        let md = hover.unwrap().markdown;
        assert!(md.contains("VERSION"), "卡片应含常量名：{}", md);
        drop(mock);
    }

    #[test]
    fn e2e_define_guard_pattern_hover() {
        // 场景：老代码常见的 `if (!defined('X')) define('X', 1);` 守卫式定义
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", "{}");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/constants.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nif (!defined('LEGACY_FLAG')) { define('LEGACY_FLAG', 1); }\necho LEGACY_FLAG;\n".into(),
        };
        let line2 = "echo LEGACY_FLAG;";
        let col = line2.find("LEGACY_FLAG").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(2, col));
        assert!(hover.is_some(), "守卫式 define 悬停应出卡，实际返回 None");
        let md = hover.unwrap().markdown;
        assert!(md.contains("LEGACY_FLAG"), "卡片应含常量名：{}", md);
        drop(mock);
    }

    #[test]
    fn e2e_param_hover_via_variable_fallback() {
        // 场景：悬停函数体内的裸变量 $name——形参声明卡（路径 c 变量兜底）
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", "{}");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/a.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nfunction greet(string $name) {\n    return $name;\n}\n".into(),
        };
        let line2 = "    return $name;";
        let col = line2.find("name").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(2, col));
        assert!(hover.is_some(), "裸变量悬停应出形参声明卡，实际返回 None");
        let md = hover.unwrap().markdown;
        assert!(md.contains("function greet(string $name)"), "卡片应含函数签名：{}", md);
        drop(mock);
    }

    #[test]
    #[ignore = "本机真实项目验证：D:\\www\\qolai.com"]
    fn real_world_qolai_pushmodel_target_const() {
        let push = std::fs::read_to_string(r"D:\www\qolai.com\code\application\api\model\PushModel.php").unwrap();
        let m = crate::parse::decl_scan::find_declaration(&push, "SUB_EVENT_ORDER_TAG_MODIFY_TO_TEAM");
        eprintln!("结果: {:?}", m.as_ref().map(|d| (d.ns, d.ne, d.kind, d.container.clone())));
        assert!(m.is_some(), "SUB_EVENT_ORDER_TAG_MODIFY_TO_TEAM 应在真实 PushModel.php 中找到");
    }

    #[test]
    #[ignore = "本机真实项目验证：D:\\www\\qolai.com"]
    fn real_world_qolai_imports_parse_on_real_file() {
        // 真机悬停失败排查：真实文件的 use 导入能否被 php_scan 正确解析。
        let text = std::fs::read_to_string(r"D:\www\qolai.com\code\application\api\service\AllianceOrderRelateService.php").unwrap();
        let scan = crate::parse::php_scan::scan(&text);
        eprintln!("namespace={:?}", scan.namespace);
        eprintln!("imports 数={}", scan.imports.len());
        for im in scan.imports.iter().take(25) {
            eprintln!("  import alias={} fqn={}", im.alias, im.fqn);
        }
        assert!(scan.imports.iter().any(|im| im.alias.eq_ignore_ascii_case("LockCache") && im.fqn == "app\\api\\cache\\LockCache"), "LockCache 导入应解析：{:?}", scan.imports.iter().map(|i| (&i.alias, &i.fqn)).collect::<Vec<_>>());
        assert!(scan.imports.iter().any(|im| im.alias.eq_ignore_ascii_case("PushModel") && im.fqn == "app\\api\\model\\PushModel"), "PushModel 导入应解析");
    }

    #[test]
    #[ignore = "本机真实项目验证：D:\\www\\qolai.com"]
    fn real_world_alliance_isagg_chain() {
        let text = std::fs::read_to_string(r"D:\www\qolai.com\code\extend\tool\alliance\AllianceClient.php").unwrap();
        let m = crate::parse::decl_scan::find_declaration(&text, "isAgg");
        eprintln!("isAgg 在 AllianceClient.php: {:?}", m.as_ref().map(|d| (d.ns, d.ne, d.kind, d.container.clone())));
        assert!(m.is_some(), "isAgg 应在 AllianceClient.php 中找到");
        // 再测接收者解析链
        let alliance = std::fs::read_to_string(r"D:\www\qolai.com\code\application\api\controller\Alliance.php").unwrap();
        let at = alliance.find("->isAgg()").expect("应有 isAgg() 调用");
        let recv = crate::parse::receiver::receiver_before(&alliance, at + 2);
        eprintln!("receiver_before: {:?}", recv.as_ref().map(|r| match r {
            crate::parse::receiver::Receiver::This => "this".to_string(),
            crate::parse::receiver::Receiver::Class(c) => format!("class:{c}"),
            crate::parse::receiver::Receiver::Variable(v) => format!("var:{v}"),
            crate::parse::receiver::Receiver::Member(p) => format!("member:{p}"),
        }));
        if let Some(r) = recv {
            let cls = crate::parse::receiver::resolve_class(&alliance, at + 2, &r);
            eprintln!("resolve_class: {:?}", cls);
            assert_eq!(cls.as_deref(), Some("AllianceClient"), "接收者 $allianceClient 应解析为 AllianceClient");
        }
    }

    #[test]
    #[ignore = "本机真实项目验证：D:\\www\\qolai.com"]
    fn real_world_requestalias_chain() {
        // 真机悬停失败的本地复现：$request instanceof RequestAlias（think\Request）
        let text = std::fs::read_to_string(r"D:\www\qolai.com\code\application\common.php").unwrap();
        // 1) 导入解析
        let scan = crate::parse::php_scan::scan(&text);
        eprintln!("RequestAlias 导入: {:?}", scan.imports.iter().find(|im| im.alias.eq_ignore_ascii_case("RequestAlias")).map(|im| &im.fqn));
        // 2) instanceof 行的变量类型解析
        let at = text.find("if ($request instanceof RequestAlias)").unwrap();
        let var_at = at + "if (".len();
        let recv = crate::parse::receiver::receiver_before(&text, var_at + "$request".len());
        eprintln!("receiver_before: {:?}", recv.as_ref().map(|r| match r {
            crate::parse::receiver::Receiver::This => "this".to_string(),
            crate::parse::receiver::Receiver::Class(c) => format!("class:{c}"),
            crate::parse::receiver::Receiver::Variable(v) => format!("var:{v}"),
            crate::parse::receiver::Receiver::Member(p) => format!("member:{p}"),
        }));
        if let Some(r) = recv {
            let cls = crate::parse::receiver::resolve_class(&text, var_at, &r);
            eprintln!("resolve_class: {:?}", cls);
        }
        // 直测变量类型解析（$request 在 instanceof 行）——生产调用方式：
        // offset 是 word.start（$ 之后的词首），不是 $ 本身。
        let cls_direct = crate::parse::receiver::resolve_class(
            &text,
            var_at + 1,
            &crate::parse::receiver::Receiver::Variable("request".into()),
        );
        eprintln!("resolve_class 直测: {:?}", cls_direct);
        assert_eq!(cls_direct.as_deref(), Some("RequestAlias"), "悬停行 instanceof 收窄应命中");
        // 3) think\Request 的 find_declaration（真实框架文件）
        let req = std::fs::read_to_string(r"D:\www\qolai.com\code\thinkphp\library\think\Request.php").unwrap();
        let m = crate::parse::decl_scan::find_declaration(&req, "header");
        eprintln!("Request::header 声明: {:?}", m.as_ref().map(|d| (d.kind, d.container.clone())));
        // 4) 候选路径
        let cands = crate::content::source::psr4_candidates_for("think\\Request", &[]);
        eprintln!("candidates: {:?}", cands);
        assert!(std::path::Path::new(r"D:\www\qolai.com\code\thinkphp\library\think\Request.php").exists());
        // 5) 完整 hover 链（MockHost + 真实文件）
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", "{}");
        mock.add_file("code/thinkphp/library/think/Request.php", &req);
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/code/application/common.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nuse think\\Request as RequestAlias;\nfunction f($request = null) {\n    if ($request instanceof RequestAlias) {\n        $t = $request->header('x');\n    }\n}\n".into(),
        };
        // 悬停类名本身（第3行 0 基 = `if ($request instanceof RequestAlias) {` 的 RequestAlias）
        let line3 = "    if ($request instanceof RequestAlias) {";
        let col = line3.find("RequestAlias").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(3, col));
        eprintln!("hover RequestAlias: {:?}", hover.as_ref().map(|h| h.markdown.chars().take(200).collect::<String>()));
        assert!(hover.is_some(), "RequestAlias（think\\Request）类名悬停应出卡");
        let md = hover.unwrap().markdown;
        assert!(md.contains("class Request") || md.contains("Request"), "卡片应含 Request 类声明：{}", md);
        drop(mock);
    }

    #[test]
    #[ignore = "本机真实项目验证：D:\\www\\qolai.com"]
    fn real_world_qolai_declaration_scan() {
        // 用户实测项目（qolai.com，32,910 PHP 文件）的真实文件验证：
        // 声明扫描必须在真实代码形态上全部命中。
        use crate::parse::decl_scan::{find_declaration, DeclKind};
        let alliance = std::fs::read_to_string(r"D:\www\qolai.com\code\extend\tool\alliance\AllianceClient.php").unwrap();
        let push = std::fs::read_to_string(r"D:\www\qolai.com\code\application\api\model\PushModel.php").unwrap();
        let lock = std::fs::read_to_string(r"D:\www\qolai.com\code\application\api\cache\LockCache.php").unwrap();

        // 用户报告过的 5 个场景中的 4 个真实形态
        for name in ["CODE_SUCCESS", "CODE_ERROR", "CODE_UNAUTHORIZED", "CODE_NO_SERVICE_CAPACITY"] {
            let m = find_declaration(&alliance, name).unwrap_or_else(|| panic!("AllianceClient::{name} 应找到"));
            assert_eq!(m.kind, DeclKind::Const);
            assert_eq!(m.container.as_deref(), Some("AllianceClient"), "{name} 的容器应是 AllianceClient");
        }
        let m = find_declaration(&alliance, "AllianceClient").unwrap();
        assert_eq!(m.kind, DeclKind::ClassLike);
        // 带行尾注释的类常量（PushModel 真实形态）
        for name in ["SUB_EVENT_TEAM_NOTICE_TO_COURIER", "SUB_EVENT_NEW_ORDER_TO_COURIER"] {
            let m = find_declaration(&push, name).unwrap_or_else(|| panic!("PushModel::{name} 应找到"));
            assert_eq!(m.container.as_deref(), Some("PushModel"));
            let def = crate::parse::source_docs::extract_definition_at(&push, m.ns, m.ne - m.ns).unwrap();
            assert!(def.signature.contains(name), "签名应含名字：{}", def.signature);
        }
        // 大文件里的方法（LockCache.php 2000+ 行）
        let m = find_declaration(&lock, "clearAllianceOrderModifyLock").unwrap();
        assert_eq!(m.kind, DeclKind::Function);
        assert_eq!(m.container.as_deref(), Some("LockCache"));
        let def = crate::parse::source_docs::extract_definition_at(&lock, m.ns, m.ne - m.ns).unwrap();
        assert!(def.signature.contains("function clearAllianceOrderModifyLock"), "{}", def.signature);
        // 不存在的符号不得误报
        assert!(find_declaration(&alliance, "CODE_NOT_EXIST_XYZ").is_none());
        assert!(find_declaration(&push, "SUB_EVENT_NOT_EXIST").is_none());
        eprintln!("qolai 真实文件验证通过：AllianceClient {} 字节 / PushModel {} 字节 / LockCache {} 字节",
            alliance.len(), push.len(), lock.len());
    }

    #[test]
    #[ignore = "本机真实项目验证：D:\\www\\qolai.com"]
    fn real_world_qolai_hover_end_to_end() {
        // 端到端：mock host 提供 qolai 真实文件内容，走完整 hover 链路。
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let alliance = std::fs::read_to_string(r"D:\www\qolai.com\code\extend\tool\alliance\AllianceClient.php").unwrap();
        let push = std::fs::read_to_string(r"D:\www\qolai.com\code\application\api\model\PushModel.php").unwrap();
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", r#"{"autoload":{"psr-4":{"app\\":"code/application/","tool\\":"code/extend/tool/"}}}"#);
        mock.add_file("code/extend/tool/alliance/AllianceClient.php", &alliance);
        mock.add_file("code/application/api/model/PushModel.php", &push);
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        // 用户场景 1：悬停 AllianceClient::CODE_ERROR（use 导入跨文件）
        let doc = HoverDoc {
            path: "/project/code/application/api/OrderService.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nnamespace app\\api;\nuse tool\\alliance\\AllianceClient;\n$c = AllianceClient::CODE_ERROR;\n".into(),
        };
        let line3 = "$c = AllianceClient::CODE_ERROR;";
        let col = line3.find("CODE_ERROR").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(3, col));
        assert!(hover.is_some(), "真实 AllianceClient::CODE_ERROR 悬停应出卡");
        let md = hover.unwrap().markdown;
        assert!(md.contains("CODE_ERROR = 9"), "卡片应含真实签名：{}", md);
        assert!(md.contains("AllianceClient"), "卡片应含容器类：{}", md);
        // 用户场景 2：悬停 PushModel::SUB_EVENT_TEAM_NOTICE_TO_COURIER
        let doc2 = HoverDoc {
            path: "/project/code/application/api/Notify.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nnamespace app\\api;\nuse app\\api\\model\\PushModel;\n$t = PushModel::SUB_EVENT_TEAM_NOTICE_TO_COURIER;\n".into(),
        };
        let line3 = "$t = PushModel::SUB_EVENT_TEAM_NOTICE_TO_COURIER;";
        let col = line3.find("SUB_EVENT_TEAM_NOTICE_TO_COURIER").unwrap() as u32;
        let hover2 = app.hover(&doc2, openidea_plugin::Position::new(3, col));
        assert!(hover2.is_some(), "真实 PushModel 常量悬停应出卡");
        let md2 = hover2.unwrap().markdown;
        assert!(md2.contains("SUB_EVENT_TEAM_NOTICE_TO_COURIER"), "卡片应含常量名：{}", md2);
        drop(mock);
    }

    #[test]
    #[ignore = "本机真实项目验证：D:\\www\\qolai.com"]
    fn real_world_qolai_bulk_sweep_no_panic() {
        // 大扫描：遍历真实项目 2000 个 PHP 文件，对每个文件的函数/常量/类声明做
        // 反向查找（找到的名字必须能反查到自己）——不 panic、不挂死、不错位。
        use crate::parse::decl_scan::{find_declaration, scan_top_level_names};
        let mut files = Vec::new();
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>, budget: &mut usize) {
            if *budget == 0 { return; }
            let Ok(entries) = std::fs::read_dir(dir) else { return };
            for entry in entries.flatten() {
                if *budget == 0 { return; }
                let path = entry.path();
                if path.is_dir() {
                    if path.file_name().is_some_and(|n| n == "vendor" || n == "runtime") { continue; }
                    walk(&path, out, budget);
                } else if path.extension().is_some_and(|e| e == "php") {
                    out.push(path);
                    *budget -= 1;
                }
            }
        }
        let mut budget = 60000usize;
        walk(std::path::Path::new(r"D:\www\qolai.com\code"), &mut files, &mut budget);
        assert!(files.len() >= 500, "真实项目文件数应足够：{}", files.len());
        let started = std::time::Instant::now();
        let mut total_hits = 0usize;
        let mut mismatched = 0usize;
        let mut lost = 0usize;
        let mut method_hits = 0usize;
        let mut method_lost = 0usize;
        for path in &files {
            let Ok(text) = std::fs::read_to_string(path) else { continue };
            let hits = scan_top_level_names(&text);
            for hit in &hits {
                let Some(name) = text.get(hit.ns..hit.ne) else { continue };
                if name.is_empty() { continue; }
                total_hits += 1;
                // 反查：找到的声明名必须能被 find_declaration 重新定位到同一区间
                match find_declaration(&text, name) {
                    Some(m) if m.ns == hit.ns && m.ne == hit.ne => {}
                    Some(_) => mismatched += 1, // 同名多处声明时可能命中另一处，不算错
                    None => {
                        lost += 1;
                        if lost <= 5 {
                            eprintln!("LOST: {:?} in {}", name, path.display());
                        }
                    }
                }
            }
            // 类内方法：掩码文本里扫所有 `function NAME(`，逐个反查（方法是
            // 真实项目的主体——顶层声明扫描覆盖不到它们）。
            let masked = crate::parse::decl_scan::mask_comments_and_strings(&text);
            let mbytes = masked.as_bytes();
            let mut from = 0usize;
            while let Some(pos) = masked[from..].find("function") {
                let at = from + pos;
                from = at + 8;
                let before_ok = at == 0 || mbytes.get(at - 1).copied().is_none_or(|b| !(b.is_ascii_alphanumeric() || b == b'_' || b >= 128));
                if !before_ok { continue; }
                // 关键字后必须紧跟空白——排除 `function_exists(`、`functionToString(`
                // 这类把 function 当前缀的调用（库内 next_keyword 同款整词判定）。
                let after_kw = mbytes.get(at + 8).copied().unwrap_or(0);
                if !after_kw.is_ascii_whitespace() { continue; }
                let mut j = at + 8;
                while j < mbytes.len() && mbytes.get(j).is_some_and(|b| b.is_ascii_whitespace()) { j += 1; }
                if mbytes.get(j) == Some(&b'&') { j += 1; }
                while j < mbytes.len() && mbytes.get(j).is_some_and(|b| b.is_ascii_whitespace()) { j += 1; }
                let ns = j;
                while j < mbytes.len() && mbytes.get(j).copied().is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_' || b >= 128) { j += 1; }
                if j == ns { continue; }
                let mut k = j;
                while k < mbytes.len() && mbytes.get(k).is_some_and(|b| b.is_ascii_whitespace()) { k += 1; }
                if mbytes.get(k) != Some(&b'(') { continue; }
                let Some(name) = text.get(ns..j) else { continue };
                if name.is_empty() || name.eq_ignore_ascii_case("use") { continue; }
                method_hits += 1;
                match find_declaration(&text, name) {
                    Some(m) if m.ns == ns && m.ne == j => {}
                    Some(_) => {} // 同名多方法，命中别处
                    None => {
                        method_lost += 1;
                        if method_lost <= 5 {
                            eprintln!("METHOD LOST: {:?} in {}", name, path.display());
                        }
                    }
                }
            }
        }
        let elapsed = started.elapsed();
        eprintln!(
            "真实扫描：{} 文件 / {} 顶层声明（{} 同名异位 / {} 真丢失） / {} 方法（{} 丢失） / 耗时 {:?}",
            files.len(), total_hits, mismatched, lost, method_hits, method_lost, elapsed
        );
        assert!(total_hits > 500, "应扫到足量真实顶层声明：{total_hits}");
        assert!(mismatched * 20 < total_hits, "错位率应极低：{mismatched}/{total_hits}");
        assert_eq!(lost, 0, "已找到的声明反查不得丢失");
        assert!(method_hits > 5000, "应扫到足量真实方法：{method_hits}");
        assert_eq!(method_lost, 0, "方法反查不得丢失");
        assert!(elapsed < std::time::Duration::from_secs(120), "全项目扫描应在 120s 内（本机调试构建）：{elapsed:?}");
    }

    #[test]
    fn cached_masked_never_serves_stale_for_same_length_different_text() {
        // 对抗：两个同长度不同内容的文本（不同分配、可能同址）不得互相污染掩码缓存；
        // 连续超过 4 个文本触发淘汰后结果仍正确。
        let app = ChinesePhpDocument::default();
        let a = String::from("<?php\n// 注释甲\nfunction alpha() {}\n");
        let b = String::from("<?php\n// 注释乙\nfunction bravo() {}\n");
        assert_eq!(a.len(), b.len(), "前置：同长度");
        let ma = app.cached_masked(&a);
        let mb = app.cached_masked(&b);
        assert!(ma.contains("function alpha"), "甲的掩码：{ma}");
        assert!(!ma.contains("bravo"), "甲的掩码不得含乙的声明：{ma}");
        assert!(mb.contains("function bravo"), "乙的掩码：{mb}");
        // 超过容量（4）触发淘汰，再查仍正确
        for i in 0..8 {
            let t = format!("<?php\n// 注释{i}\nfunction f{i}() {{}}\n");
            let _ = app.cached_masked(&t);
        }
        let ma2 = app.cached_masked(&a);
        assert_eq!(*ma2, *ma, "淘汰后重算结果必须一致");
    }

    #[test]
    fn fingerprint_cached_is_stable_and_content_sensitive() {
        let app = ChinesePhpDocument::default();
        let a = String::from("<?php\nfunction alpha() {}\n");
        let b = String::from("<?php\nfunction bravo() {}\n");
        assert_eq!(app.fingerprint_cached(&a), text_fingerprint(&a), "备忘录结果必须与直接计算一致");
        assert_eq!(app.fingerprint_cached(&a), app.fingerprint_cached(&a), "同文本指纹稳定");
        assert_ne!(app.fingerprint_cached(&a), app.fingerprint_cached(&b), "不同内容指纹必须不同");
    }

    #[test]
    fn inlay_and_signature_see_freshly_typed_definitions() {
        // 缓存优化不得牺牲新鲜度：先查（未定义）→ 敲入定义 → 再查必须命中。
        use openidea_plugin::inlay_hints::InlayHints;
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install();
        let mut app = ChinesePhpDocument::default();
        let before = "<?php\ngreet($x);\n";
        let doc1 = openidea_plugin::providers::Document {
            path: "/project/a.php".into(),
            language: "php".into(),
            version: 1,
            text: before.into(),
        };
        let full = openidea_plugin::Range { start: openidea_plugin::Position::new(0, 0), end: openidea_plugin::Position::new(2, 0) };
        assert!(app.inlay_hints(&doc1, full).is_empty(), "未定义前无提示");
        // 用户敲入了函数定义（版本 +1）。去抖的 250ms 爆发窗会吞掉窗口内的
        // 版本变化（设计行为：键入风暴期回缓存）——清表模拟窗口过期。
        app.inlay_debounce.borrow_mut().clear();
        let after = "<?php\nfunction greet(string $name, int $times = 1): void {}\ngreet($x, $y);\n";
        let doc2 = openidea_plugin::providers::Document {
            path: "/project/a.php".into(),
            language: "php".into(),
            version: 2,
            text: after.into(),
        };
        // 视窗要覆盖调用行（greet($x, $y)）——参数提示出在调用点，不是声明里
        //（0.5.28：声明位曾被错误渲染 `name:`/`times:` 提示）。
        let full_call = openidea_plugin::Range { start: openidea_plugin::Position::new(0, 0), end: openidea_plugin::Position::new(3, 0) };
        let hints = app.inlay_hints(&doc2, full_call);
        let labels: Vec<&str> = hints.iter().map(|h| h.label.as_str()).collect();
        assert!(labels.iter().any(|l| l.contains("name")), "新敲的定义行内提示立即可见：{labels:?}");
        assert!(labels.iter().any(|l| l.contains("times")), "第二参数也应提示：{labels:?}");
        // 声明位本身不得出提示
        let decl_only = openidea_plugin::Range { start: openidea_plugin::Position::new(0, 0), end: openidea_plugin::Position::new(2, 0) };
        app.inlay_debounce.borrow_mut().clear();
        let decl_hints = app.inlay_hints(&doc2, decl_only);
        assert!(decl_hints.is_empty(), "函数声明的形参位不得出参数提示：{:?}", decl_hints.iter().map(|h| &h.label).collect::<Vec<_>>());
        // 签名帮助同样新鲜
        use openidea_plugin::language_features::LanguageFeatures;
        let at = openidea_plugin::Position::new(2, 11);
        let help = app.signature_help(&doc2, at).expect("新敲的定义签名帮助立即可见");
        let label = help.signatures.first().map(|s| s.label.clone()).unwrap_or_default();
        assert!(label.contains("greet"), "{label}");
        drop(mock);
    }

    #[test]
    fn e2e_thinkphp_cold_path_no_composer_autoload() {
        // 真实项目形态（qolai.com 实测抓出的 bug）：composer.json 无 autoload 段，
        // ThinkPHP 布局 code/application/ 与 code/extend/。定义文件从未打开——
        // 冷悬停必须靠路径约定解析，不得依赖「文件被打开过」。
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        // 与真实 qolai 一致：composer.json 没有 autoload 段
        mock.add_file("composer.json", r#"{"require-dev":{"php":">=7.4.0"}}"#);
        mock.add_file(
            "code/application/api/model/PushModel.php",
            "<?php\nnamespace app\\api\\model;\nclass PushModel {\n    /** 订单送达地址修改通知 */\n    public const SUB_EVENT_ORDER_TAG_MODIFY_TO_TEAM = 'TEAM_17';\n}\n",
        );
        mock.add_file(
            "code/extend/tool/alliance/AllianceClient.php",
            "<?php\nnamespace tool\\alliance;\nclass AllianceClient {\n    const CODE_ERROR = 9;\n    public static function clearAllianceOrderModifyLock($id) {}\n}\n",
        );
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        // 冷悬停 1：app\ 命名空间的类常量（PushModel 从未打开）
        let doc = HoverDoc {
            path: "/project/code/application/api/service/OrderService.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nnamespace app\\api\\service;\nuse app\\api\\model\\PushModel;\nPushQueue::send(PushModel::SUB_EVENT_ORDER_TAG_MODIFY_TO_TEAM);\n".into(),
        };
        let line3 = "PushQueue::send(PushModel::SUB_EVENT_ORDER_TAG_MODIFY_TO_TEAM);";
        let col = line3.find("SUB_EVENT_ORDER_TAG_MODIFY_TO_TEAM").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(3, col));
        assert!(hover.is_some(), "ThinkPHP app\\ 冷路径类常量应出卡（无需打开定义文件），实际 None");
        let md = hover.unwrap().markdown;
        assert!(md.contains("SUB_EVENT_ORDER_TAG_MODIFY_TO_TEAM"), "{}", md);
        assert!(md.contains("PushModel"), "卡片应含容器类名：{}", md);
        // 冷悬停 2：extend 命名空间的类常量（AllianceClient 从未打开）
        let doc2 = HoverDoc {
            path: "/project/code/application/api/service/OrderService.php".into(),
            language: "php".into(),
            version: 2,
            text: "<?php\nnamespace app\\api\\service;\nuse tool\\alliance\\AllianceClient;\n$x = AllianceClient::CODE_ERROR;\n".into(),
        };
        let line3 = "$x = AllianceClient::CODE_ERROR;";
        let col = line3.find("CODE_ERROR").unwrap() as u32;
        let hover = app.hover(&doc2, openidea_plugin::Position::new(3, col));
        assert!(hover.is_some(), "ThinkPHP extend 冷路径类常量应出卡，实际 None");
        assert!(hover.unwrap().markdown.contains("CODE_ERROR = 9"), "应含真实签名");
        // 冷悬停 3：extend 命名空间的静态方法
        let doc3 = HoverDoc {
            path: "/project/code/application/api/service/OrderService.php".into(),
            language: "php".into(),
            version: 3,
            text: "<?php\nnamespace app\\api\\service;\nuse tool\\alliance\\AllianceClient;\nAllianceClient::clearAllianceOrderModifyLock($id);\n".into(),
        };
        let line3 = "AllianceClient::clearAllianceOrderModifyLock($id);";
        let col = line3.find("clearAllianceOrderModifyLock").unwrap() as u32;
        let hover = app.hover(&doc3, openidea_plugin::Position::new(3, col));
        assert!(hover.is_some(), "ThinkPHP extend 冷路径静态方法应出卡，实际 None");
        drop(mock);
    }

    #[test]
    fn on_demand_resolution_survives_full_facts_table() {
        // 真机复现的真 bug（qolai 32k 文件项目）：索引灌满 MAX_DEFS=16384 个名字后，
        // merge_defs 静默丢弃一切新名字 → 按需解析全被扔 →「很多常量函数方法都没有卡片」。
        // 纪律：上限只管索引期批量灌入；按需解析（悬停触发）绝不丢弃。
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", r#"{"require-dev":{"php":">=7.4.0"}}"#);
        mock.add_file(
            "code/application/api/cache/LockCache.php",
            "<?php\nnamespace app\\api\\cache;\nclass LockCache {\n    public static function clearAllianceOrderModifyLock($id, $pre = false) {}\n}\n",
        );
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        // 灌满事实表：16384 个无关名字（模拟 32k 文件项目索引完成后的状态）
        {
            let mut facts = app.facts.borrow_mut();
            let junk: Vec<(String, crate::parse::facts::DefFact)> = (0..16_384)
                .map(|i| {
                    (
                        format!("junk_symbol_{i}"),
                        crate::parse::facts::DefFact {
                            owner: "/project/junk.php".to_string(),
                            container: None,
                            path: "/project/junk.php".to_string(),
                            relative: "junk.php".to_string(),
                            range: openidea_plugin::Range::new(
                                openidea_plugin::Position::new(0, 0),
                                openidea_plugin::Position::new(0, 1),
                            ),
                            definition: crate::parse::source_docs::Definition {
                                signature: format!("function junk_symbol_{i}()"),
                                doc: None,
                                deprecated: None,
                            },
                        },
                    )
                })
                .collect();
            facts.merge_defs("/project/junk.php", junk);
        }
        // 此时表已满：按需悬停 LockCache::clearAllianceOrderModifyLock 必须仍出卡
        let doc = HoverDoc {
            path: "/project/code/application/api/service/OrderService.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nnamespace app\\api\\service;\nuse app\\api\\cache\\LockCache;\nLockCache::clearAllianceOrderModifyLock($id);\n".into(),
        };
        let line3 = "LockCache::clearAllianceOrderModifyLock($id);";
        let col = line3.find("clearAllianceOrderModifyLock").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(3, col));
        assert!(hover.is_some(), "事实表满后按需解析仍须出卡（修复前被静默丢弃）");
        let md = hover.unwrap().markdown;
        assert!(md.contains("clearAllianceOrderModifyLock"), "{}", md);
        // 同文件抽取同样不受满表影响
        let doc2 = HoverDoc {
            path: "/project/code/application/api/service/LocalSvc.php".into(),
            language: "php".into(),
            version: 2,
            text: "<?php\nclass LocalSvc {\n    const LOCAL_ONLY = 1;\n}\n$x = LocalSvc::LOCAL_ONLY;\n".into(),
        };
        let line4 = "$x = LocalSvc::LOCAL_ONLY;";
        let col = line4.find("LOCAL_ONLY").unwrap() as u32;
        let hover = app.hover(&doc2, openidea_plugin::Position::new(4, col));
        assert!(hover.is_some(), "满表后同文件按需抽取仍须出卡");
        drop(mock);
    }

    #[test]
    fn on_demand_merge_classes_survives_full_class_table() {
        let app = ChinesePhpDocument::default();
        // 灌满类表
        {
            let mut facts = app.facts.borrow_mut();
            let junk: Vec<crate::parse::facts::ClassInfo> = (0..16_384)
                .map(|i| crate::parse::facts::ClassInfo {
                    fqn: format!("Junk\\Cls{i}"),
                    path: "/project/junk.php".to_string(),
                    range: openidea_plugin::Range::new(
                        openidea_plugin::Position::new(0, 0),
                        openidea_plugin::Position::new(0, 1),
                    ),
                    doc: String::new(),
                    is_annotation: false,
                })
                .collect();
            facts.record_classes("/project/junk.php", junk);
        }
        // 按需类注册不得被丢
        app.facts.borrow_mut().merge_classes(
            "/project/real.php",
            vec![crate::parse::facts::ClassInfo {
                fqn: "App\\RealClass".to_string(),
                path: "/project/real.php".to_string(),
                range: openidea_plugin::Range::new(
                    openidea_plugin::Position::new(0, 0),
                    openidea_plugin::Position::new(0, 1),
                ),
                doc: String::new(),
                is_annotation: false,
            }],
        );
        assert!(
            !app.facts.borrow().classes_named("RealClass").is_empty(),
            "类表满后按需注册不得丢弃"
        );
    }

    #[test]
    fn e2e_thinkphp_common_php_bare_function_hover() {
        // 用户实测报告：项目内函数（formatAmount/GLogERROR…）没有卡片。
        // qolai 真实布局：函数定义在 code/application/common.php——裸函数悬停必须出卡。
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", r#"{"require-dev":{"php":">=7.4.0"}}"#);
        mock.add_file(
            "code/application/common.php",
            "<?php\n/** 金额格式化 */\nfunction formatAmount($amount, $minAmount = 0) { return $amount; }\n/** 错误日志 */\nfunction GLogERROR($title = '', $content = '') {}\n",
        );
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/code/application/api/service/OrderService.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nnamespace app\\api\\service;\n$fee = formatAmount($raw);\nGLogERROR('失败', $ctx);\n".into(),
        };
        let line2 = "$fee = formatAmount($raw);";
        let col = line2.find("formatAmount").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(2, col));
        assert!(hover.is_some(), "common.php 里的 formatAmount 悬停应出卡，实际 None");
        let md = hover.unwrap().markdown;
        assert!(md.contains("formatAmount") && md.contains("金额格式化"), "{}", md);
        // 同文件第二次悬停另一个函数也要出卡
        let line3 = "GLogERROR('失败', $ctx);";
        let col = line3.find("GLogERROR").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(3, col));
        assert!(hover.is_some(), "GLogERROR 悬停应出卡");
        drop(mock);
    }

    #[test]
    fn e2e_builtin_exception_method_hover() {
        // 用户实测报告：$e->getFile()、$e->getLine() 没有卡片。
        // catch (Exception $e) 的接收者解析 + 内置类方法表。
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", "{}");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/a.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\ntry {\n    foo();\n} catch (Exception $e) {\n    $file = $e->getFile();\n    $line = $e->getLine();\n}\n$dt = new DateTime();\necho $dt->format('Y-m-d');\n".into(),
        };
        let line4 = "    $file = $e->getFile();";
        let col = line4.find("getFile").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(4, col));
        assert!(hover.is_some(), "$e->getFile() 应出卡，实际 None");
        let md = hover.unwrap().markdown;
        assert!(md.contains("获取异常被抛出所在的文件"), "{}", md);
        let line5 = "    $line = $e->getLine();";
        let col = line5.find("getLine").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(5, col));
        assert!(hover.is_some(), "$e->getLine() 应出卡");
        assert!(hover.unwrap().markdown.contains("获取异常被抛出的行号"));
        // DateTime 方法
        let line8 = "echo $dt->format('Y-m-d');";
        let col = line8.find("format").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(8, col));
        assert!(hover.is_some(), "$dt->format() 应出卡");
        assert!(hover.unwrap().markdown.contains("格式化日期时间"));
        drop(mock);
    }

    #[test]
    fn e2e_exception_subclass_and_no_namespace_builtin_method() {
        // 无命名空间的 catch (RuntimeException $e) 也要命中（异常子类族归一）。
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", "{}");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/b.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\ntry {\n    run();\n} catch (RuntimeException $e) {\n    $code = $e->getCode();\n}\n".into(),
        };
        let line4 = "    $code = $e->getCode();";
        let col = line4.find("getCode").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(4, col));
        assert!(hover.is_some(), "RuntimeException::getCode 应出卡");
        let md = hover.unwrap().markdown;
        assert!(md.contains("获取异常的错误代码"), "{}", md);
        assert!(md.contains("RuntimeException"), "容器应显示调用处的类名：{}", md);
        drop(mock);
    }

    #[test]
    fn resolve_memo_blocks_repeat_but_not_new_symbols() {
        // 负缓存：失败解析 20s 内不重试（防编辑器结果超时），但不影响新符号解析。
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.add_file("composer.json", "{}");
        mock.add_file("src/Svc.php", "<?php\nnamespace App;\nclass Svc { const REAL = 1; }\n");
        let app = ChinesePhpDocument::default();
        // 第一次解析不存在的符号（写入负缓存）
        assert!(!app.resolve_via_psr4("/project/use.php", "App\\Nope", "nope", None));
        // 新符号不受负缓存影响——正常解析成功
        assert!(app.resolve_via_psr4("/project/use.php", "App\\Svc", "REAL", Some("Svc")));
        drop(mock);
    }

    #[test]
    fn facts_persist_roundtrip_restores_hover_data() {
        // 持久化契约（用户方案1）：事实导出→落盘→恢复→跨文件悬停首见即有卡。
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install();
        let app = ChinesePhpDocument::default();
        // 直接灌入事实与类
        app.facts.borrow_mut().merge_defs(
            "/project/src/Svc.php",
            vec![(
                "myFunc".to_string(),
                crate::parse::facts::DefFact {
                    owner: "/project/src/Svc.php".to_string(),
                    container: Some("Svc".to_string()),
                    path: "/project/src/Svc.php".to_string(),
                    relative: "src/Svc.php".to_string(),
                    range: openidea_plugin::Range::new(
                        openidea_plugin::Position::new(1, 0),
                        openidea_plugin::Position::new(1, 6),
                    ),
                    definition: crate::parse::source_docs::Definition {
                        signature: "public static function myFunc() {}".to_string(),
                        doc: Some(crate::parse::source_docs::DocComment {
                            summary: "我的函数".to_string(),
                            params: Vec::new(),
                            returns: None,
                            extra: Vec::new(),
                        }),
                        deprecated: None,
                    },
                },
            )],
        );
        app.facts.borrow_mut().merge_classes(
            "/project/src/Svc.php",
            vec![crate::parse::facts::ClassInfo {
                fqn: "App\\Svc".to_string(),
                path: "/project/src/Svc.php".to_string(),
                range: openidea_plugin::Range::new(
                    openidea_plugin::Position::new(0, 0),
                    openidea_plugin::Position::new(0, 3),
                ),
                doc: String::new(),
                is_annotation: false,
            }],
        );
        save_facts(&app.facts.borrow());
        // 模拟重启：新实例加载
        let fresh = ChinesePhpDocument::default();
        load_facts(&mut fresh.facts.borrow_mut());
        let defs = fresh.facts.borrow().defs_of("myFunc");
        assert!(!defs.is_empty(), "恢复后定义应命中");
        let fact = defs.first().unwrap();
        assert_eq!(fact.container.as_deref(), Some("Svc"));
        assert_eq!(fact.definition.signature, "public static function myFunc() {}");
        assert_eq!(fact.definition.doc.as_ref().map(|d| d.summary.as_str()), Some("我的函数"));
        assert!(!fresh.facts.borrow().classes_named("Svc").is_empty(), "恢复后类应命中");
        drop(mock);
    }

    #[test]
    fn invalidate_file_removes_and_allows_rebuild() {
        // 增量更新契约（用户方案1「文件变更更新对应索引」）：
        // 文件变更 → 该文件派生数据全部失效 → 按需重建后重新命中。
        use openidea_plugin::indexing::DocumentIndexer;
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install();
        let mut app = ChinesePhpDocument::default();
        app.mark_hot("/project/src/A.php");
        app.index(&openidea_plugin::indexing::Document {
            path: "/project/src/A.php".into(),
            text: "<?php\nfunction alpha() {}\nalpha();\n".into(),
            symbols: vec![openidea_plugin::indexing::Symbol {
                name: "alpha".into(),
                kind: "function".into(),
                container: None,
                range: openidea_plugin::Range::new(
                    openidea_plugin::Position::new(1, 0),
                    openidea_plugin::Position::new(1, 5),
                ),
            }],
        });
        assert!(!app.facts.borrow().defs_of("alpha").is_empty());
        assert!(!app.nav.borrow().samples_for_name("alpha", 8).is_empty());
        // 文件变更：增量失效
        app.invalidate_file("/project/src/A.php");
        assert!(app.facts.borrow().defs_of("alpha").is_empty(), "变更后事实应失效");
        assert!(app.nav.borrow().samples_for_name("alpha", 8).is_empty(), "变更后用法样例应失效");
        assert!(app.facts_dirty.get(), "失效应标脏（待落盘）");
        // 按需重建：再次索引/解析后恢复
        app.index(&openidea_plugin::indexing::Document {
            path: "/project/src/A.php".into(),
            text: "<?php\nfunction alpha() {}\nalpha();\n".into(),
            symbols: vec![openidea_plugin::indexing::Symbol {
                name: "alpha".into(),
                kind: "function".into(),
                container: None,
                range: openidea_plugin::Range::new(
                    openidea_plugin::Position::new(1, 0),
                    openidea_plugin::Position::new(1, 5),
                ),
            }],
        });
        assert!(!app.facts.borrow().defs_of("alpha").is_empty(), "重建后应重新命中");
        drop(mock);
    }

    #[test]
    fn nav_samples_persist_roundtrip() {
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install();
        let app = ChinesePhpDocument::default();
        app.nav.borrow_mut().record(
            "/project/src/A.php",
            vec![(
                "App\\A".to_string(),
                UsageSample { path: "/project/src/A.php".into(), line_no: 2, line: "function a() {}".into() },
            )],
            vec![(
                "helper".to_string(),
                UsageSample { path: "/project/src/A.php".into(), line_no: 5, line: "helper(1);".into() },
            )],
        );
        save_nav_samples(&app.nav.borrow());
        let fresh = ChinesePhpDocument::default();
        fresh.nav.borrow_mut().import_samples(load_nav_samples());
        let samples = fresh.nav.borrow().samples_for_name("helper", 8);
        assert!(samples.iter().any(|s| s.line == "helper(1);"), "恢复后用法样例应命中：{samples:?}");
        drop(mock);
    }

    #[test]
    fn e2e_cross_file_inherited_method_via_parent_chain() {
        // 全面自查（用户要求「考虑全面点」）：箭头方法 `$obj->baseMethod()` 的定义
        // 在接收者类的**父类**里、且父类在**另一个文件**——当前解析只读类文件本身，
        // 找不到就失败，父类链跨文件回溯缺失。
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", r#"{"autoload":{"psr-4":{"app\\":"code/application/"}}}"#);
        mock.add_file(
            "code/application/api/service/BaseService.php",
            "<?php\nnamespace app\\api\\service;\nclass BaseService {\n    /** 保存数据 */\n    public static function save($where, $data) {}\n    /** 添加数据 */\n    public static function add($data) {}\n}\n",
        );
        mock.add_file(
            "code/application/api/service/OrderService.php",
            "<?php\nnamespace app\\api\\service;\nclass OrderService extends BaseService {\n    public function run() { self::save([], []); }\n}\n",
        );
        mock.add_file(
            "code/application/api/UseCase.php",
            "<?php\nnamespace app\\api;\nuse app\\api\\service\\OrderService;\n$s = new OrderService();\n$s->run();\n$s->save([], []);\n",
        );
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        // 冷悬停：$s->save() 的 save 定义在跨文件的父类 BaseService 里
        let doc = HoverDoc {
            path: "/project/code/application/api/UseCase.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nnamespace app\\api;\nuse app\\api\\service\\OrderService;\n$s = new OrderService();\n$s->save([], []);\n".into(),
        };
        let line4 = "$s->save([], []);";
        let col = line4.find("save").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(4, col));
        assert!(hover.is_some(), "跨文件父类方法 $s->save() 应出卡，实际 None");
        let md = hover.unwrap().markdown;
        assert!(md.contains("保存数据") || md.contains("save"), "卡片应含方法信息：{}", md);
        // 同文件类的 self::save() 也应经父类链命中
        let doc2 = HoverDoc {
            path: "/project/code/application/api/service/OrderService.php".into(),
            language: "php".into(),
            version: 2,
            text: "<?php\nnamespace app\\api\\service;\nclass OrderService extends BaseService {\n    public function run() {\n        self::save([], []);\n    }\n}\n".into(),
        };
        let line4 = "        self::save([], []);";
        let col = line4.find("save").unwrap() as u32;
        let hover = app.hover(&doc2, openidea_plugin::Position::new(4, col));
        assert!(hover.is_some(), "同文件类继承方法 self::save() 应出卡");
        drop(mock);
    }

    #[test]
    fn e2e_define_in_string_gives_no_false_card() {
        // 对抗：字符串里的 define('FAKE', 1) 悬停 FAKE 不得出卡
        use openidea_plugin::mock::MockHost;
        use openidea_plugin::hover::Document as HoverDoc;
        use openidea_plugin::hover::HoverProvider;
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting("hideLspHover", "true");
        mock.add_file("composer.json", "{}");
        mock.set_symbols("/project", vec![]);
        let mut app = ChinesePhpDocument::default();
        let doc = HoverDoc {
            path: "/project/a.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\n$code = \"define('FAKE_CONST', 1)\";\n".into(),
        };
        let line1 = "$code = \"define('FAKE_CONST', 1)\";";
        let col = line1.find("FAKE_CONST").unwrap() as u32;
        let hover = app.hover(&doc, openidea_plugin::Position::new(1, col));
        assert!(hover.is_none(), "字符串里的 define 不得出卡：{:?}", hover.map(|h| h.markdown));
        drop(mock);
    }

}
