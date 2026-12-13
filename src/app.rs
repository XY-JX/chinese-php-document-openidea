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
    /// 键为 (path, 文本长度)，内容变了长度多半也变；长度相同则复用。
    pub(crate) scan_cache: RefCell<Option<(String, usize, crate::parse::php_scan::PhpScan)>>,
    /// 分词缓存：避免每次 hover 都全文分词并分配 Token 向量。
    pub(crate) tokens_cache: RefCell<Option<(String, usize, Vec<crate::parse::call::Token>)>>,
}

impl ChinesePhpDocument {
    /// 取文档的扫描结果（带缓存）：同一文档同一长度不重复全文扫描。
    pub(crate) fn cached_scan(&self, doc: &openidea_plugin::hover::Document) -> crate::parse::php_scan::PhpScan {
        use std::ops::Deref;
        {
            let cache = self.scan_cache.borrow();
            if let Some((path, len, scan)) = cache.deref()
                && *len == doc.text.len()
                && path == &doc.path
            {
                return scan.clone();
            }
        }
        let scan = crate::parse::php_scan::scan(&doc.text);
        *self.scan_cache.borrow_mut() = Some((doc.path.clone(), doc.text.len(), scan.clone()));
        scan
    }

    /// 取文档的分词结果（带缓存）：同一文档同一长度不重复全文分词。
    pub(crate) fn cached_tokens(&self, doc: &openidea_plugin::hover::Document) -> Vec<crate::parse::call::Token> {
        use std::ops::Deref;
        {
            let cache = self.tokens_cache.borrow();
            if let Some((path, len, tokens)) = cache.deref()
                && *len == doc.text.len()
                && path == &doc.path
            {
                return tokens.clone();
            }
        }
        let tokens = crate::parse::call::tokenize(&doc.text);
        *self.tokens_cache.borrow_mut() = Some((doc.path.clone(), doc.text.len(), tokens.clone()));
        tokens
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

    /// 源码卡片入口：词法分析给出的调用/词位 → 卡片。
    pub(crate) fn hover_to(&self, doc: &openidea_plugin::hover::Document, word: &call::Call, language: &str) -> Option<openidea_plugin::hover::Hover> {
        let card = self.source_card(doc, word, language)?;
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
}
