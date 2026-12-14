//! 插件核心状态、生命周期与设置同步。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use openidea_plugin::host::Project;
use openidea_plugin::{
    Context, Error, Event, EventKind, Invocation, NotificationLevel, Plugin, StatusItem, host,
};

use crate::support::annotation::AnnotationIndex;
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
    /// 项目注解类索引。
    pub(crate) annotations: RefCell<AnnotationIndex>,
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
                && at.elapsed() <= crate::support::annotation::INDEX_TTL
            {
                return value.clone();
            }
        }
        // 预算护栏：每窗口限次新 find_hits（读文件+全文抽定义），缓存命中不受影响。
        let (since, used) = match self.deprecated_budget.get() {
            Some((since, used)) if since.elapsed() <= crate::support::annotation::INDEX_TTL => (since, used),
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
                && at.elapsed() <= crate::support::annotation::INDEX_TTL
            {
                return value.clone();
            }
        }
        // 预算护栏：窗口内限次新搜索（缓存命中不受影响），防连环悬停打爆全文搜索。
        let (since, used) = match self.usage_budget.get() {
            Some((since, used)) if since.elapsed() <= crate::support::annotation::INDEX_TTL => (since, used),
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
                && at.elapsed() <= crate::support::annotation::INDEX_TTL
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
                let project = host::project_of(&path).ok_or_else(|| Error::Failed("文件不在项目中".into()))?;
                let index = crate::support::annotation::build(&project);
                let message = format!("已重建索引：{} 个注解类（扫描 {} 个 PHP 文件）", index.items.len(), index.files);
                *self.annotations.borrow_mut() = index;
                self.source_cache.borrow_mut().clear();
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
