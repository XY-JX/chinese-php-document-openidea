mod call;
mod settings_sync;
mod source_docs;

use openidea_plugin::hover::{Document, Hover, HoverProvider};
use openidea_plugin::host::Project;
use openidea_plugin::{host, Context, Error, Event, EventKind, Invocation, NotificationLevel, Plugin, Position, Range, register_plugin, text};

// 由 Node 构建器从 php/doc-zh 官方中文译本生成静态有序表，避免首次 Hover 解析整份 JSON。
include!("../data/functions.rs");
// PHP 内置函数名单（php/doc-en 函数页文件名），用于开关开启时的未翻译兜底。
include!("../data/builtins.rs");

const MAX_DOCUMENT: usize = 2 * 1024 * 1024;
const MAX_MARKDOWN: usize = 60 * 1024;
const SETTING_HIDE_LSP: &str = "hideLspHover";
const SETTINGS_PATH: &str = ".openidea/settings.toml";
const ATTRIBUTION: &str = "\n\n---\nPHP 手册中文译本 · PHP Documentation Group 与中文翻译小组（CC BY 3.0+）\n\n内容取自官方仓库 php/doc-zh 的对应函数页；签名与行为以当前官方手册为准。";

/// PHP 关键字：不为这些词生成源码悬浮。
const PHP_KEYWORDS: &[&str] = &[
    "if", "else", "elseif", "foreach", "function", "return", "class", "new", "echo", "print",
    "include", "include_once", "require", "require_once", "while", "for", "switch", "case",
    "default", "break", "continue", "try", "catch", "finally", "throw", "yield", "match", "fn",
    "const", "static", "public", "private", "protected", "abstract", "final", "interface",
    "trait", "enum", "use", "namespace", "global", "isset", "unset", "empty", "list", "array",
    "exit", "die", "clone", "instanceof", "and", "or", "xor", "as", "do", "goto", "declare",
];

#[derive(Default)]
struct ChinesePhpDocument;

fn document_for(name: &str) -> Option<&'static str> {
    let at = DOCUMENTS.binary_search_by_key(&name, |(key, _)| *key).ok()?;
    Some(DOCUMENTS[at].1)
}

fn is_builtin(name: &str) -> bool {
    BUILTIN_NAMES.binary_search(&name).is_ok()
}

// 兜底：内置函数但未收录翻译时，至少给出官方中文手册入口。
fn fallback_markdown(name: &str) -> String {
    let manual = format!("https://www.php.net/manual/zh/function.{}.php", name.replace('_', "-"));
    format!("**`{name}`**（暂未收录中文文档）\n\n[PHP 官方中文手册]({manual})")
}

fn hover_content(name: &str, translated: Option<&str>, hide_lsp: bool, builtin: bool) -> Option<String> {
    match translated {
        Some(description) => Some(format!("{description}{ATTRIBUTION}")),
        None if hide_lsp && builtin => Some(fallback_markdown(name)),
        None => None,
    }
}

/// 开关开启时为框架/自定义符号生成悬浮：查项目符号索引，取定义行与 docblock。
fn source_hover(doc_path: &str, name: &str) -> Option<String> {
    let projects = host::projects().ok()?;
    let project = projects.iter()
        .find(|p| p.root().ok().is_some_and(|root| doc_path.starts_with(&root)))
        .or_else(|| projects.first())?;
    let root = project.root().unwrap_or_default();
    let mut parts: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for symbol in project.symbols(name, 8).ok()?.iter()
        .filter(|s| s.name.eq_ignore_ascii_case(name)).take(3) {
        let relative = symbol.location.path.strip_prefix(&root)
            .unwrap_or(&symbol.location.path).trim_start_matches(['/', '\\']);
        let marker = format!("{relative}:{}", symbol.location.range.start.line);
        if seen.contains(&marker) { continue; }
        seen.push(marker);
        let source = project.read_file(relative).ok()?;
        let definition = source_docs::extract_definition(&source, name)?;
        let label = match &symbol.container {
            Some(container) if !container.is_empty() => format!("{container}::{}", symbol.name),
            _ => symbol.name.clone(),
        };
        let mut block = format!("**`{label}`** · {}\n\n```php\n{}\n```", symbol.kind, definition.signature);
        if let Some(doc) = definition.doc {
            let brief: Vec<&str> = doc.lines().take(8).collect();
            block.push_str(&format!("\n\n{}", brief.join("\n")));
        }
        block.push_str(&format!("\n\n`{relative}`"));
        parts.push(block);
    }
    if parts.is_empty() { return None; }
    Some(format!("**来自项目源码**\n\n{}", parts.join("\n\n---\n\n")))
}

fn sync_project(project: &Project, hide: bool) {
    let current = project.read_file(SETTINGS_PATH).unwrap_or_default();
    match settings_sync::apply_hide_lsp(&current, hide) {
        Ok((next, changed)) => {
            if !changed { return; }
            match project.write_file(SETTINGS_PATH, &next) {
                Ok(()) => host::notify(NotificationLevel::Info, "PHP 中文文档", if hide {
                    "已隐藏 PHP 语言服务器悬浮，只显示中文文档；重新打开项目后生效。"
                } else {
                    "已恢复 PHP 语言服务器悬浮；重新打开项目后生效。"
                }),
                Err(error) => host::notify(NotificationLevel::Warning, "PHP 中文文档",
                    &format!("写入项目设置失败（{error:?}）。可在 设置 › 插件 中为本插件授予项目写入权限后重试。")),
            }
        }
        Err(message) => host::notify(NotificationLevel::Warning, "PHP 中文文档", &message),
    }
}

fn sync_all(ctx: Option<&Invocation>) {
    let hide = host::setting_bool(SETTING_HIDE_LSP).unwrap_or(false);
    let mut synced: Vec<String> = Vec::new();
    if let Some(project) = ctx.and_then(|ctx| ctx.project()) {
        if let Ok(root) = project.root() { synced.push(root); }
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

impl Plugin for ChinesePhpDocument {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        host::subscribe(EventKind::SettingsChanged)?;
        sync_all(None);
        Ok(())
    }

    fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        for event in events {
            if let Event::Other { kind, .. } = event {
                if kind == "settings-changed" {
                    sync_all(Some(ctx));
                }
            }
        }
    }

    fn run_command(&mut self, id: &str, _: &Invocation, _: Option<&str>) -> Result<Option<String>, Error> {
        Err(Error::NotFound(id.into()))
    }
}

impl HoverProvider for ChinesePhpDocument {
    fn hover(&mut self, doc: &Document, at: Position) -> Option<Hover> {
        if doc.language != "php" || doc.text.len() > MAX_DOCUMENT { return None; }
        let hide_lsp = host::setting_bool(SETTING_HIDE_LSP).unwrap_or(false);
        if let Some(call) = call::function_at(&doc.text, at.line, at.character) {
            if let Some(markdown) = hover_content(
                &call.name,
                document_for(&call.name),
                hide_lsp,
                is_builtin(&call.name),
            ) {
                if markdown.len() > MAX_MARKDOWN { return None; }
                return Some(Hover::new(markdown).range(Range {
                    start: text::position(&doc.text, call.start),
                    end: text::position(&doc.text, call.end),
                }));
            }
        }
        if hide_lsp {
            let word = call::word_at(&doc.text, at.line, at.character)?;
            if PHP_KEYWORDS.iter().any(|keyword| word.name.eq_ignore_ascii_case(keyword)) {
                return None;
            }
            let markdown = source_hover(&doc.path, &word.name)?;
            if markdown.len() > MAX_MARKDOWN { return None; }
            return Some(Hover::new(markdown).range(Range {
                start: text::position(&doc.text, word.start),
                end: text::position(&doc.text, word.end),
            }));
        }
        None
    }
}

register_plugin!(ChinesePhpDocument, hover);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    fn document(language: &str, source: &str) -> Document {
        Document { language: language.into(), text: source.into(), ..Document::default() }
    }

    #[test]
    fn generated_table_is_nonempty_sorted_and_bounded() {
        assert!(DOCUMENTS.len() >= 5);
        assert!(DOCUMENTS.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(BUILTIN_NAMES.len() >= 1000);
        assert!(BUILTIN_NAMES.windows(2).all(|pair| pair[0] < pair[1]));
        for (_, markdown) in DOCUMENTS {
            assert!(markdown.len() + ATTRIBUTION.len() < MAX_MARKDOWN);
        }
    }

    #[test]
    fn representative_functions_have_chinese_documents() {
        for name in ["strlen", "strpos", "array_map", "json_encode", "mb_strlen"] {
            let text = document_for(name).unwrap_or_else(|| panic!("缺失文档：{name}"));
            assert!(text.chars().any(|c| ('\u{3400}'..='\u{9fff}').contains(&c)));
            assert!(text.trim_start().starts_with("**"), "应以中文标题开头：{name}");
            assert!(is_builtin(name), "应登记为内置函数：{name}");
        }
        assert!(document_for("not_a_real_php_builtin_987654").is_none());
    }

    #[test]
    fn hover_returns_name_range_and_attribution() {
        let _mock = MockHost::install();
        let doc = document("php", "<?php STRLEN('x');");
        let hover = ChinesePhpDocument.hover(&doc, Position { line: 0, character: 8 }).unwrap();
        assert!(hover.markdown.contains("CC BY 3.0"));
        assert!(hover.markdown.contains("PHP 手册中文译本"));
        assert_eq!(hover.range, Some(Range {
            start: Position { line: 0, character: 6 },
            end: Position { line: 0, character: 12 },
        }));
    }

    #[test]
    fn hover_ignores_other_languages_unknown_functions_and_strings() {
        let _mock = MockHost::install();
        let at = Position { line: 0, character: 8 };
        assert!(ChinesePhpDocument.hover(&document("javascript", "<?php strlen('x');"), at).is_none());
        assert!(ChinesePhpDocument.hover(&document("php", "<?php unknown_987();"), at).is_none());
        assert!(ChinesePhpDocument.hover(&document("php", "<?php 'strlen(x)';"), at).is_none());
    }

    #[test]
    fn fallback_shows_only_for_builtins_when_hide_enabled() {
        let fallback = hover_content("strlen", None, true, true).unwrap();
        assert!(fallback.contains("暂未收录中文文档"));
        assert!(fallback.contains("https://www.php.net/manual/zh/function.strlen.php"));
        assert!(hover_content("my_helper", None, true, false).is_none());
        assert!(hover_content("strlen", None, false, true).is_none());
    }

    #[test]
    fn translated_documents_dominate_over_fallback() {
        let content = hover_content("strlen", Some("正文"), true, true).unwrap();
        assert!(content.starts_with("正文"));
        assert!(!content.contains("暂未收录"));
    }
}
