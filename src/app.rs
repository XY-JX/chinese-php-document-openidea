//! 插件核心状态、生命周期与设置同步。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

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

/// 插件核心状态：开关缓存、源码悬浮缓存、注解索引。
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
    /// 文档扫描缓存：同一文档同一内容不重复全文扫描（悬浮热路径）。
    /// 键为 (path, 文档版本, 文本指纹)——文本一变即失效，同长度改写也不例外。
    pub(crate) scan_cache: RefCell<Option<(String, u64, u64, crate::parse::php_scan::PhpScan)>>,
    /// 分词缓存：避免每次 hover 都全文分词并分配 Token 向量（键同上）。
    pub(crate) tokens_cache: RefCell<TokensCache>,
    /// 用户代码弃用缓存：`(类短名\0函数名)` → (构建时间, 弃用消息)。
    pub(crate) deprecated_cache: RefCell<TtlCache>,
    /// 项目内用法缓存：函数名 → (构建时间, 卡片段)。
    pub(crate) usage_cache: RefCell<TtlCache>,
    /// 用法搜索预算窗口：(窗口起点, 已用新搜索次数)。
    pub(crate) usage_budget: Cell<Option<(std::time::Instant, u32)>>,
    /// 项目符号定义缓存：`(路径\0类\0名)` → (构建时间, 定义)。
    pub(crate) definition_cache: RefCell<DefinitionCache>,
    /// 弃用解析预算窗口（同用法预算：限次新 find_hits，缓存命中不计）。
    pub(crate) deprecated_budget: Cell<Option<(std::time::Instant, u32)>>,
}

/// 分词缓存槽：(path, 文档版本, 文本指纹) + 分词结果。
type TokensCache = Option<(String, u64, u64, Vec<crate::parse::call::Token>)>;
/// TTL 字符串缓存槽：键 → (构建时间, 值)。
type TtlCache = HashMap<String, (std::time::Instant, Option<String>)>;
/// 定义缓存槽：键 → (构建时间, 结构化定义)。
type DefinitionCache = HashMap<String, (std::time::Instant, Option<crate::parse::source_docs::Definition>)>;
/// 类解析缓存槽：键（路径\0小写短名）→ (构建时间, 同名类候选)。
type ClassCache = HashMap<String, (std::time::Instant, Vec<ClassInfo>)>;

/// 各类缓存的统一 TTL。
pub(crate) const CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(60);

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
/// 显式限定（名字含 `\`，含前导 `\`）或已通过 `use` 导入的引用必须精确
/// 命中 FQN——绝不把 `@\Vendor\Route` 改写/跳转到无关的 `Local\Route`。
pub(crate) fn short_fallback_allowed(raw: &str, file: &crate::parse::php_scan::PhpScan) -> bool {
    let trimmed = raw.trim_start_matches('\\');
    if trimmed.contains('\\') {
        return false;
    }
    !file.imports.iter().any(|im| im.alias.eq_ignore_ascii_case(trimmed))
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
    pub(crate) fn cached_scan(&self, doc: &openidea_plugin::hover::Document) -> crate::parse::php_scan::PhpScan {
        use std::ops::Deref;
        let fingerprint = text_fingerprint(&doc.text);
        {
            let cache = self.scan_cache.borrow();
            if let Some((path, version, fp, scan)) = cache.deref()
                && path == &doc.path
                && *version == doc.version
                && *fp == fingerprint
            {
                return scan.clone();
            }
        }
        let scan = crate::parse::php_scan::scan(&doc.text);
        *self.scan_cache.borrow_mut() = Some((doc.path.clone(), doc.version, fingerprint, scan.clone()));
        scan
    }

    /// 取文档的分词结果（带缓存）：文档版本与文本指纹都相同才复用。
    pub(crate) fn cached_tokens(&self, doc: &openidea_plugin::hover::Document) -> Vec<crate::parse::call::Token> {
        use std::ops::Deref;
        let fingerprint = text_fingerprint(&doc.text);
        {
            let cache = self.tokens_cache.borrow();
            if let Some((path, version, fp, tokens)) = cache.deref()
                && path == &doc.path
                && *version == doc.version
                && *fp == fingerprint
            {
                return tokens.clone();
            }
        }
        let tokens = crate::parse::call::tokenize(&doc.text);
        *self.tokens_cache.borrow_mut() = Some((doc.path.clone(), doc.version, fingerprint, tokens.clone()));
        tokens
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
        // 预算护栏：每窗口限次新 find_hits（读文件+全文抽定义），缓存命中不受影响。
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
        let key = name.to_ascii_lowercase();
        {
            let cache = self.usage_cache.borrow();
            if let Some((at, value)) = cache.deref().get(&key)
                && at.elapsed() <= CACHE_TTL
            {
                return value.clone();
            }
        }
        // 预算护栏：窗口内限次新搜索（缓存命中不受影响），防连环悬停打爆全文搜索。
        let (since, used) = match self.usage_budget.get() {
            Some((since, used)) if since.elapsed() <= CACHE_TTL => (since, used),
            _ => (std::time::Instant::now(), 0),
        };
        if used >= crate::content::usages::SEARCH_BUDGET {
            return None;
        }
        self.usage_budget.set(Some((since, used + 1)));
        let value = crate::content::usages::usages_block(doc_path, name);
        let mut cache = self.usage_cache.borrow_mut();
        if cache.len() >= 512 { cache.clear(); }
        cache.insert(key, (std::time::Instant::now(), value.clone()));
        value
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
        let value = source::source_hover(doc_path, name, preferred, language);
        let mut cache = self.source_cache.borrow_mut();
        if cache.len() >= 512 { cache.clear(); }
        cache.insert(key, value.clone());
        value
    }

    /// 源码卡片入口：词法分析给出的调用/词位 → 卡片（含项目内用法样例）。
    pub(crate) fn hover_to(&self, doc: &openidea_plugin::hover::Document, word: &call::Call, language: &str) -> Option<openidea_plugin::hover::Hover> {
        let card = self.source_card(doc, word, language)?;
        let card = match self.usages_cached(&doc.path, &word.name) {
            Some(usages) => format!("{card}\n\n{usages}"),
            None => card,
        };
        if card.len() > MAX_MARKDOWN { return None; }
        Some(openidea_plugin::hover::Hover::new(card).range(openidea_plugin::Range {
            start: openidea_plugin::text::position(&doc.text, word.start),
            end: openidea_plugin::text::position(&doc.text, word.end),
        }))
    }
}

impl Plugin for ChinesePhpDocument {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        host::subscribe(EventKind::SettingsChanged)?;
        sync_all(None);
        set_coverage_status();
        Ok(())
    }

    fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        for event in events {
            if let Event::Other { kind, .. } = event
                && kind == "settings-changed" {
                    self.hide_lsp.set(None);
                    self.source_cache.borrow_mut().clear();
                    self.scan_cache.borrow_mut().take();
                    self.tokens_cache.borrow_mut().take();
                    sync_all(Some(ctx));
                }
        }
    }

    fn run_command(&mut self, id: &str, ctx: &Invocation, _: Option<&str>) -> Result<Option<String>, Error> {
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
            other => Err(Error::NotFound(other.into())),
        }
    }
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
    fn usage_search_respects_budget() {
        use openidea_plugin::TextSearch;
        use openidea_plugin::mock::MockHost;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};
        let mock = MockHost::install();
        let calls = Arc::new(AtomicU32::new(0));
        let count = calls.clone();
        mock.on_search(move |_q, _l| {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(TextSearch::default())
        });
        let app = ChinesePhpDocument::default();
        for i in 0..12 {
            app.usages_cached("/project/a.php", &format!("fn{i}"));
        }
        let fired = calls.load(Ordering::SeqCst);
        assert!(fired <= crate::content::usages::SEARCH_BUDGET, "搜索预算应限制新搜索次数：{fired}");
        // 缓存命中不耗预算：重查已问过的名字不再触发搜索
        for i in 0..12 {
            app.usages_cached("/project/a.php", &format!("fn{i}"));
        }
        assert_eq!(calls.load(Ordering::SeqCst), fired, "缓存命中不应触发搜索");
    }
}
