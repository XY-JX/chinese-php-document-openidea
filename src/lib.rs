mod call;
mod receiver;
mod settings_sync;
mod source_docs;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use openidea_plugin::hover::{Document, Hover, HoverProvider};
use openidea_plugin::host::Project;
use openidea_plugin::{host, Context, Error, Event, EventKind, Invocation, NotificationLevel, Plugin, Position, Range, register_plugin, text};

// 由 Node 构建器从 php/doc-zh 官方中文译本生成静态有序表，避免首次 Hover 解析整份 JSON。
include!("../data/functions.rs");
// 未收录中文翻译的内置函数，保留 php/doc-en 官方英文原文。
include!("../data/functions_en.rs");
// 内置常量文档（大小写敏感），同为中英双表。
include!("../data/constants.rs");
include!("../data/constants_en.rs");
// PHP 内置函数名单（php/doc-en 函数页文件名），用于兜底判断。
include!("../data/builtins.rs");

const MAX_DOCUMENT: usize = 2 * 1024 * 1024;
const MAX_MARKDOWN: usize = 60 * 1024;
const SETTING_HIDE_LSP: &str = "hideLspHover";
const SETTINGS_PATH: &str = ".openidea/settings.toml";
const ATTRIBUTION_ZH: &str = "\n\n---\nPHP 手册中文译本 · PHP Documentation Group 与中文翻译小组（CC BY 3.0+）\n\n内容取自官方仓库 php/doc-zh 的对应函数页；签名与行为以当前官方手册为准。";
const ATTRIBUTION_EN: &str = "\n\n---\nPHP Manual · PHP Documentation Group（CC BY 3.0+）\n\n未收录中文翻译，以上为 php/doc-en 官方英文原文；签名与行为以当前官方手册为准。";

/// PHP 关键字：不为这些词生成源码悬浮。
const PHP_KEYWORDS: &[&str] = &[
    "if", "else", "elseif", "foreach", "function", "return", "class", "new", "echo", "print",
    "include", "include_once", "require", "require_once", "while", "for", "switch", "case",
    "default", "break", "continue", "try", "catch", "finally", "throw", "yield", "match", "fn",
    "const", "static", "public", "private", "protected", "abstract", "final", "interface",
    "trait", "enum", "use", "namespace", "global", "isset", "unset", "empty", "list", "array",
    "exit", "die", "clone", "instanceof", "and", "or", "xor", "as", "do", "goto", "declare",
];

/// 源码卡片支持的其他语言（PHP 之外）；注释原样输出、不翻译。
const SUPPORTED_LANGUAGES: &[&str] = &[
    "python", "javascript", "typescript", "javascriptreact", "typescriptreact",
    "go", "rust", "java", "kotlin", "csharp", "cpp", "c", "ruby", "swift",
];

#[derive(Default)]
struct ChinesePhpDocument {
    /// 开关值缓存：None 表示未读取，settings-changed 时失效。
    hide_lsp: Cell<Option<bool>>,
    /// 源码悬浮缓存：同名符号不重复查索引与读文件。
    source_cache: RefCell<HashMap<String, Option<String>>>,
}

fn document_for(name: &str) -> Option<&'static str> {
    let at = DOCUMENTS.binary_search_by_key(&name, |(key, _)| *key).ok()?;
    Some(DOCUMENTS[at].1)
}

fn original_for(name: &str) -> Option<&'static str> {
    let at = DOCUMENTS_EN.binary_search_by_key(&name, |(key, _)| *key).ok()?;
    Some(DOCUMENTS_EN[at].1)
}

fn constant_for(name: &str) -> Option<&'static str> {
    let at = CONSTANTS.binary_search_by_key(&name, |(key, _)| *key).ok()?;
    Some(CONSTANTS[at].1)
}

fn constant_original_for(name: &str) -> Option<&'static str> {
    let at = CONSTANTS_EN.binary_search_by_key(&name, |(key, _)| *key).ok()?;
    Some(CONSTANTS_EN[at].1)
}

/// 内置常量卡片：优先中文，开关开启时未翻译的显示英文原文。
fn constant_content(name: &str, hide_lsp: bool) -> Option<String> {
    if let Some(translated) = constant_for(name) {
        return Some(format!("{translated}{ATTRIBUTION_ZH}"));
    }
    if !hide_lsp { return None; }
    constant_original_for(name).map(|original| format!("{original}{ATTRIBUTION_EN}"))
}

/// PHP 超全局变量简卡：类型维度与官方手册入口。
fn superglobal_card(name: &str) -> Option<String> {
    let (summary, kind) = match name {
        "_GET" => ("HTTP GET 参数", "array"),
        "_POST" => ("HTTP POST 参数", "array"),
        "_COOKIE" => ("HTTP Cookie", "array"),
        "_FILES" => ("上传文件", "array"),
        "_ENV" => ("环境变量", "array"),
        "_REQUEST" => ("请求参数（GET/POST/Cookie 合并）", "array"),
        "_SERVER" => ("执行环境与请求信息", "array"),
        "_SESSION" => ("会话数据", "array"),
        "GLOBALS" => ("全局变量表", "array"),
        _ => return None,
    };
    let manual = "https://www.php.net/manual/zh/reserved.variables.php";
    Some(format!(
        "**`{name}`**\n\n类型：`{kind}` · {summary}\n\n[PHP 官方中文手册]({manual})"
    ))
}

fn is_builtin(name: &str) -> bool {
    BUILTIN_NAMES.binary_search(&name).is_ok()
}

/// 兜底：内置函数既无译文也无原文时，至少给出官方中文手册入口。
fn fallback_markdown(name: &str) -> String {
    let manual = format!("https://www.php.net/manual/zh/function.{}.php", name.replace('_', "-"));
    format!("**`{name}`**（暂未收录文档）\n\n[PHP 官方中文手册]({manual})")
}

fn pick_content(name: &str, zh: Option<&str>, en: Option<&str>, hide_lsp: bool, builtin: bool) -> Option<String> {
    if let Some(translated) = zh {
        return Some(format!("{translated}{ATTRIBUTION_ZH}"));
    }
    if !hide_lsp { return None; }
    if let Some(original) = en {
        return Some(format!("{original}{ATTRIBUTION_EN}"));
    }
    if builtin { return Some(fallback_markdown(name)); }
    None
}

/// 开关开启时为框架/自定义符号生成悬浮：查项目符号索引，取定义行与注释。
/// `preferred` 为接收者解析出的类短名，命中时只展示对应实现，其余作兜底。
fn source_hover(doc_path: &str, name: &str, preferred: Option<&str>, language: &str) -> Option<String> {
    let projects = host::projects().ok()?;
    let project = projects.iter()
        .find(|p| p.root().ok().is_some_and(|root| doc_path.starts_with(&root)))
        .or_else(|| projects.first())?;
    let root = project.root().unwrap_or_default();
    let symbols = project.symbols(name, 8).ok()?;
    let candidates: Vec<_> = symbols.iter().filter(|s| s.name.eq_ignore_ascii_case(name)).collect();
    let picked: Vec<_> = match preferred {
        Some(preferred) => {
            let matched: Vec<_> = candidates.iter().copied()
                .filter(|s| s.container.as_deref()
                    .map(|c| receiver::short_name(c).eq_ignore_ascii_case(preferred))
                    .unwrap_or(false))
                .collect();
            if matched.is_empty() { candidates } else { matched }
        }
        None => candidates,
    };
    let mut blocks: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for symbol in picked.iter().take(3) {
        let relative = symbol.location.path.strip_prefix(&root)
            .unwrap_or(&symbol.location.path).trim_start_matches(['/', '\\']);
        let marker = format!("{relative}:{}", symbol.location.range.start.line);
        if seen.contains(&marker) { continue; }
        seen.push(marker);
        let Ok(source) = project.read_file(relative) else { continue; };
        let Some(definition) = source_docs::extract_definition_for(&source, name, language) else { continue; };
        blocks.push(render_source_block(&symbol.container, &definition, relative, &symbol.location.path, language));
    }
    if blocks.is_empty() { return None; }
    Some(blocks.join("\n\n---\n\n"))
}

fn file_uri(path: &str) -> String {
    let p = path.replace('\\', "/").replace('%', "%25").replace(' ', "%20");
    if p.starts_with('/') { format!("file://{p}") } else { format!("file:///{p}") }
}

fn byte_before_dollar(text: &str, start: usize) -> bool {
    start.checked_sub(1).and_then(|i| text.as_bytes().get(i)).copied() == Some(b'$')
}

/// 源码悬浮的卡片布局：容器名 → 签名 → 分隔线 → 一句话标题 → 参数速览 → 来源。
fn render_source_block(
    container: &Option<String>,
    definition: &source_docs::Definition,
    relative: &str,
    absolute: &str,
    language: &str,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(container) = container.as_deref().filter(|c| !c.is_empty()) {
        parts.push(format!("**`{container}`**"));
    }
    // 围栏按语言高亮：PHP 需 <?php 触发解析；Python 签名补 `...` 函数体；其余补空体。
    let body = match language {
        "php" => format!("<?php\n{} {{}}", definition.signature),
        "python" => {
            let signature = definition.signature.trim_end();
            if signature.ends_with(':') { format!("{signature} ...") } else { format!("{signature}: ...") }
        }
        _ => format!("{} {{}}", definition.signature),
    };
    parts.push(format!("```{language}\n{body}\n```"));
    parts.push("---".to_string());
    match &definition.doc {
        Some(doc) => {
            let mut paragraphs = doc.summary.split("\n\n").map(str::trim).filter(|p| !p.is_empty());
            if let Some(title) = paragraphs.next() {
                parts.push(format!("**{title}**"));
            }
            for rest in paragraphs {
                parts.push(rest.to_string());
            }
            if !doc.params.is_empty() {
                let chips: Vec<String> = doc.params.iter().map(|(head, _)| format!("`{head}`")).collect();
                parts.push(format!("参数：{}", chips.join(" · ")));
                // 有描述时补全参数说明；速览 chips 保留一行。
                if doc.params.iter().any(|(_, desc)| !desc.is_empty()) {
                    let rows: Vec<String> = doc.params.iter()
                        .map(|(head, desc)| {
                            if desc.is_empty() { format!("- `{head}`") } else { format!("- `{head}`：{desc}") }
                        })
                        .collect();
                    parts.push(format!("### 参数\n\n{}", rows.join("\n")));
                }
            }
            if let Some((kind, desc)) = &doc.returns {
                let line = if desc.is_empty() { format!("返回 `{kind}`。") } else { format!("返回 `{kind}`：{desc}") };
                parts.push(format!("### 返回值\n\n{line}"));
            }
            if !doc.extra.is_empty() {
                let rows: Vec<String> = doc.extra.iter().map(|extra| format!("- {extra}")).collect();
                parts.push(rows.join("\n"));
            }
        }
        None => {}
    }
    parts.push(format!("来源：[`{relative}`]({})", file_uri(absolute)));
    parts.join("\n\n")
}

fn sync_project(project: &Project, hide: bool) {
    let current = project.read_file(SETTINGS_PATH).unwrap_or_default();
    match settings_sync::apply_hide_lsp(&current, hide) {
        Ok((next, changed)) => {
            if !changed { return; }
            match project.write_file(SETTINGS_PATH, &next) {
                Ok(()) => prompt_reload(project, hide),
                Err(error) => host::notify(NotificationLevel::Warning, "PHP 中文文档",
                    &format!("写入项目设置失败（{error:?}）。可在 设置 › 插件 中为本插件授予项目写入权限后重试。")),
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
                    self.hide_lsp.set(None);
                    self.source_cache.borrow_mut().clear();
                    sync_all(Some(ctx));
                }
            }
        }
    }

    fn run_command(&mut self, id: &str, _: &Invocation, _: Option<&str>) -> Result<Option<String>, Error> {
        Err(Error::NotFound(id.into()))
    }
}

impl ChinesePhpDocument {
    fn hide_lsp(&self) -> bool {
        if let Some(cached) = self.hide_lsp.get() { return cached; }
        let value = host::setting_bool(SETTING_HIDE_LSP).unwrap_or(false);
        self.hide_lsp.set(Some(value));
        value
    }

    fn source_hover_cached(&self, doc_path: &str, name: &str, preferred: Option<&str>, language: &str) -> Option<String> {
        let key = format!("{name}\u{1}{}\u{1}{language}", preferred.unwrap_or_default());
        if let Some(cached) = self.source_cache.borrow().get(&key) { return cached.clone(); }
        let value = source_hover(doc_path, name, preferred, language);
        let mut cache = self.source_cache.borrow_mut();
        if cache.len() >= 512 { cache.clear(); }
        cache.insert(key, value.clone());
        value
    }
}

impl ChinesePhpDocument {
    /// 源码卡片三级回退：项目符号卡 → 变量类型定义卡 → 文件内定义卡（常量/属性/参数/赋值/define）。
    fn source_card(&self, doc: &Document, word: &call::Call, language: &str) -> Option<String> {
        // a) 项目符号索引卡片（含 $x-> / Foo:: 接收者消歧）。
        let preferred = receiver::receiver_before(&doc.text, word.start)
            .and_then(|it| receiver::resolve_class(&doc.text, word.start, &it));
        if let Some(card) = self.source_hover_cached(&doc.path, &word.name, preferred.as_deref(), language) {
            return Some(card);
        }
        // b) 变量 → 类型定义卡片：$this/self 所在类，或类型提示/赋值解析出的类。
        let byte_before = word.start.checked_sub(1).and_then(|i| doc.text.as_bytes().get(i)).copied();
        let is_variable = language != "php" || byte_before == Some(b'$');
        let lowered = word.name.to_ascii_lowercase();
        let this_like = matches!(lowered.as_str(), "this" | "self" | "static");
        let mut resolved = if this_like {
            receiver::resolve_class(&doc.text, word.start, &receiver::Receiver::This)
        } else if is_variable {
            receiver::resolve_class(&doc.text, word.start, &receiver::Receiver::Variable(word.name.clone()))
        } else {
            None
        };
        if let Some(class) = resolved.clone() {
            if !class.eq_ignore_ascii_case(&word.name) {
                if let Some(card) = self.source_hover_cached(&doc.path, &class, Some(class.as_str()), language) {
                    return Some(card);
                }
            }
        }
        // c) 文件内定义卡片（解析出的类型降级为卡片头部标注）。
        let definition = source_docs::extract_definition_for(&doc.text, &word.name, language)?;
        if resolved.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(&word.name)) {
            resolved = None;
        }
        let root = host::projects().ok()
            .and_then(|projects| projects.first().and_then(|p| p.root().ok()))
            .unwrap_or_default();
        let relative = doc.path.strip_prefix(&root).unwrap_or(&doc.path).trim_start_matches(['/', '\\']);
        Some(render_source_block(&resolved, &definition, relative, &doc.path, language))
    }

    fn hover_to(&self, doc: &Document, word: &call::Call, language: &str) -> Option<Hover> {
        let markdown = self.source_card(doc, word, language)?;
        if markdown.len() > MAX_MARKDOWN { return None; }
        Some(Hover::new(markdown).range(Range {
            start: text::position(&doc.text, word.start),
            end: text::position(&doc.text, word.end),
        }))
    }
}

impl HoverProvider for ChinesePhpDocument {
    fn hover(&mut self, doc: &Document, at: Position) -> Option<Hover> {
        if doc.language != "php" && !SUPPORTED_LANGUAGES.contains(&doc.language.as_str()) { return None; }
        if doc.text.len() > MAX_DOCUMENT { return None; }
        let hide_lsp = self.hide_lsp();
        if doc.language == "php" {
            let analysis = call::analyze(&doc.text, at.line, at.character);
            if let Some(call) = &analysis.call {
                if let Some(markdown) = pick_content(
                    &call.name,
                    document_for(&call.name),
                    original_for(&call.name),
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
            let word = analysis.word.as_ref()?;
            // 内置常量（大小写敏感）在函数表未命中时兜底。
            if let Some(markdown) = constant_content(&word.name, hide_lsp) {
                if markdown.len() > MAX_MARKDOWN { return None; }
                return Some(Hover::new(markdown).range(Range {
                    start: text::position(&doc.text, word.start),
                    end: text::position(&doc.text, word.end),
                }));
            }
            // 超全局变量（$_SERVER 等）：类型维度简卡，不受开关限制。
            if analysis.call.is_none() && byte_before_dollar(&doc.text, word.start) {
                if let Some(markdown) = superglobal_card(&word.name) {
                    return Some(Hover::new(markdown).range(Range {
                        start: text::position(&doc.text, word.start),
                        end: text::position(&doc.text, word.end),
                    }));
                }
            }
            if !hide_lsp { return None; }
            if PHP_KEYWORDS.iter().any(|keyword| word.name.eq_ignore_ascii_case(keyword)) {
                return None;
            }
            return self.hover_to(doc, word, "php");
        }
        // 其他语言：原样源码卡片（注释不翻译），开关开启时展示。
        if !hide_lsp { return None; }
        let word = call::plain_word_at(&doc.text, at.line, at.character)?;
        self.hover_to(doc, &word, &doc.language)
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
        assert!(DOCUMENTS_EN.len() >= 100, "英文原文兜底表应有内容");
        assert!(DOCUMENTS_EN.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(BUILTIN_NAMES.len() >= 1000);
        assert!(BUILTIN_NAMES.windows(2).all(|pair| pair[0] < pair[1]));
        for (_, markdown) in DOCUMENTS.iter().chain(DOCUMENTS_EN.iter()) {
            assert!(markdown.len() + ATTRIBUTION_ZH.len() < MAX_MARKDOWN);
        }
    }

    #[test]
    fn representative_functions_have_chinese_documents() {
        for name in ["strlen", "strpos", "array_map", "json_encode", "mb_strlen"] {
            let text = document_for(name).unwrap_or_else(|| panic!("缺失文档：{name}"));
            assert!(text.chars().any(|c| ('\u{3400}'..='\u{9fff}').contains(&c)));
            assert!(text.starts_with("```php"), "应以签名置顶：{name}");
            assert!(text.contains("**") && text.contains("### 说明"), "应含中文标题与章节：{name}");
            assert!(is_builtin(name), "应登记为内置函数：{name}");
            assert!(original_for(name).is_none(), "已翻译条目不应进原文表：{name}");
        }
        assert!(document_for("not_a_real_php_builtin_987654").is_none());
    }

    #[test]
    fn hover_returns_name_range_and_attribution() {
        let _mock = MockHost::install();
        let mut plugin = ChinesePhpDocument::default();
        let doc = document("php", "<?php STRLEN('x');");
        let hover = plugin.hover(&doc, Position { line: 0, character: 8 }).unwrap();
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
        let mut plugin = ChinesePhpDocument::default();
        let at = Position { line: 0, character: 8 };
        assert!(plugin.hover(&document("javascript", "<?php strlen('x');"), at).is_none());
        assert!(plugin.hover(&document("php", "<?php unknown_987();"), at).is_none());
        assert!(plugin.hover(&document("php", "<?php 'strlen(x)';"), at).is_none());
    }

    #[test]
    fn fallback_shows_original_or_link_only_when_hide_enabled() {
        let original = pick_content("array_find", None, Some("English body"), true, true).unwrap();
        assert!(original.contains("未收录中文翻译"));
        assert!(original.contains("English body"));
        assert!(pick_content("my_helper", None, Some("English body"), false, false).is_none());
        let link = pick_content("strlen", None, None, true, true).unwrap();
        assert!(link.contains("暂未收录文档"));
        assert!(link.contains("https://www.php.net/manual/zh/function.strlen.php"));
        assert!(pick_content("my_helper", None, None, true, false).is_none());
    }

    #[test]
    fn translated_documents_dominate_over_original() {
        let content = pick_content("strlen", Some("正文"), Some("English body"), true, true).unwrap();
        assert!(content.starts_with("正文"));
        assert!(!content.contains("English body"));
    }


    #[test]
    fn constant_cards_prefer_chinese_and_handle_misses() {
        let zh = constant_content("SORT_ASC", false).expect("中文常量缺失");
        assert!(zh.chars().any(|c| ('\u{3400}'..='\u{9fff}').contains(&c)));
        assert!(constant_for("SORT_ASC").is_some());
        assert!(constant_content("NOT_A_REAL_CONST_XYZ", true).is_none());
    }

    #[test]
    fn superglobal_cards_show_type_dimension() {
        let card = superglobal_card("_SERVER").unwrap();
        assert!(card.contains("**`_SERVER`**"));
        assert!(card.contains("类型：`array`"));
        assert!(card.contains("reserved.variables.php"));
        assert!(superglobal_card("_NOT_A_SUPERGLOBAL").is_none());
    }

    #[test]
    fn reload_prompt_mentions_restart_for_both_states() {
        assert!(reload_prompt(true).contains("隐藏"));
        assert!(reload_prompt(true).contains("重新打开项目或重启"));
        assert!(reload_prompt(false).contains("恢复"));
    }
    #[test]
    fn source_card_includes_full_doc_comments() {
        let definition = source_docs::Definition {
            signature: "function apiReturn(array $data = []): Response".to_string(),
            doc: Some(source_docs::DocComment {
                summary: "接口统一返回".to_string(),
                params: vec![
                    ("array $data".to_string(), "返回数据".to_string()),
                    ("int $code".to_string(), String::new()),
                ],
                returns: Some(("Response".to_string(), "响应体".to_string())),
                extra: vec!["@see apiOk()".to_string()],
            }),
        };
        let card = render_source_block(
            &Some("app\\functions".to_string()), &definition, "app/functions.php", "D:/proj/app/functions.php", "php");
        assert!(card.starts_with("**`app\\functions`**"));
        assert!(card.contains("```php\n<?php\nfunction apiReturn(array $data = []): Response {}\n```"));
        assert!(card.contains("**接口统一返回**"));
        assert!(card.contains("### 参数\n\n- `array $data`：返回数据\n- `int $code`"));
        assert!(card.contains("### 返回值\n\n返回 `Response`：响应体"));
        assert!(card.contains("- @see apiOk()"));
        assert!(card.contains("来源：[`app/functions.php`](file:///D:/proj/app/functions.php)"));
    }

    #[test]
    fn source_card_without_descriptions_omits_detail_sections() {
        let definition = source_docs::Definition {
            signature: "function helper()".to_string(),
            doc: Some(source_docs::DocComment {
                summary: String::new(),
                params: vec![("mixed $x".to_string(), String::new())],
                returns: None,
                extra: vec![],
            }),
        };
        let card = render_source_block(&None, &definition, "a.php", "D:/proj/a.php", "php");
        assert!(!card.contains("### 参数"));
        assert!(!card.contains("### 返回值"));
        assert!(card.contains("参数：`mixed $x`"));
    }
}
