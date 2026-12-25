//! 悬浮编排：注解卡片优先，其次内置函数/常量、超全局，最后源码卡片。

use openidea_plugin::hover::{Document, Hover, HoverProvider};
use openidea_plugin::{Position, Range, text};

use crate::app::{ChinesePhpDocument, MAX_DOCUMENT, PHP_KEYWORDS};
use crate::parse::call;
use crate::content::docs;
use crate::parse::php_scan;
use crate::parse::receiver;
use crate::support::text::byte_before_dollar;

impl ChinesePhpDocument {
    /// 注解悬停卡片：FQN、所在文件与 docblock 摘要。
    pub(crate) fn annotation_hover(&self, doc: &Document, at: Position) -> Option<Hover> {
        let cursor = text::offset(&doc.text, at)?;
        // 廉价前置：不在 docblock 内就跳过全文扫描（常量/方法热路径）
        if !php_scan::cursor_in_docblock(&doc.text, cursor) {
            return None;
        }
        let file = self.cached_scan(doc);
        let (annotation, arg) = php_scan::tag_and_arg_at(&file, &doc.text, cursor)?;
        if let Some(arg) = arg {
            let key = arg.key.clone().unwrap_or_else(|| "argument".to_string());
            let mut md = format!("**PHP 注解** `@{}` — 参数 `{}` = `{}`", annotation.name, key, arg.value);
            match self.annotation_arg_target(doc, &file, &arg) {
                Some(loc) => {
                    md.push_str("\n\n→ `");
                    md.push_str(&loc.path);
                    md.push('\u{60}');
                }
                None => md.push_str("\n\n未找到该值的定义。"),
            }
            return Some(Hover::new(md));
        }
        let fqn = php_scan::resolve(&annotation.name, &file)?;
        let short = php_scan::short_name(&fqn).to_string();
        let fallback = crate::app::short_fallback_allowed(&annotation.name, &file);
        match self.class_info_cached(&doc.path, &short, Some(&fqn), fallback) {
            Some(info) => {
                let mut md = format!("**PHP 注解** `{}`\n\n{}", info.fqn, info.path);
                if !info.doc.is_empty() {
                    md.push_str("\n\n---\n\n");
                    md.push_str(&info.doc);
                }
                Some(Hover::new(md))
            }
            None => Some(Hover::new(format!("`@{fqn}`\n\nPHP 注解 — 项目中没有同名注解类。"))),
        }
    }

    /// 源码卡片三级回退：项目符号卡 → 变量类型定义卡 → 文件内定义卡。
    pub(crate) fn source_card(&self, doc: &Document, word: &call::Call, language: &str) -> Option<String> {
        // a) 项目符号索引卡片（含 $x-> / Foo:: 接收者消歧）。
        let preferred = receiver::receiver_before(&doc.text, word.start)
            .and_then(|it| receiver::resolve_class(&doc.text, word.start, &it));
        // 变量词不走项目符号路径（路径 b/c 专责）；也避免垃圾名字入队。
        if crate::support::text::byte_before_dollar(&doc.text, word.start) {
            // fall through 到 b/c
        } else {
        // a0) 索引期预渲染的定义卡：跨文件 hover 首见即完整（零远程、零降级）。
        if language == "php" {
            let scan = self.cached_scan(doc);
            let mut keys = Vec::new();
            if let Some(pref) = &preferred {
                keys.push(format!(
                    "{}#{}",
                    crate::parse::nav_edges::class_key(pref, &scan),
                    word.name
                ));
            }
            keys.push(crate::parse::nav_edges::class_key(&word.name, &scan));
            {
                let nav = self.nav.borrow();
                if let Some(card) = nav.card_for_keys(&keys) {
                    return Some(card);
                }
                // 跨命名空间 FQN 类型提示会把接收者截成短名拼错键：唯一
                // `#name` 后缀命中时补刀（歧义则宁缺——错类卡比空白更糟）。
                if let Some(card) = nav.card_by_unique_suffix(&format!("#{}", word.name)) {
                    return Some(card);
                }
            }
        }
        if let Some(card) = self.source_hover_cached(&doc.path, &word.name, preferred.as_deref(), language, &doc.text) {
            return Some(card);
        }
        }
        // b) 变量 → 类型定义卡片：$this/self 所在类，或类型提示/赋值解析出的类。
        let is_variable = language != "php" || byte_before_dollar(&doc.text, word.start);
        let lowered = word.name.to_ascii_lowercase();
        let this_like = matches!(lowered.as_str(), "this" | "self" | "static");
        let resolved = if this_like {
            receiver::resolve_class(&doc.text, word.start, &receiver::Receiver::This)
        } else if is_variable {
            receiver::resolve_class(&doc.text, word.start, &receiver::Receiver::Variable(word.name.clone()))
        } else {
            None
        };
        let container = resolved.clone().filter(|c| !c.eq_ignore_ascii_case(&word.name));
        if let Some(class) = &resolved
            && !class.eq_ignore_ascii_case(&word.name)
                && let Some(card) = self.source_hover_cached(&doc.path, class, Some(class.as_str()), language, &doc.text) {
                    return Some(card);
                }
        // c) 文件内定义卡片（解析出的类型降级为卡片头部标注）。
        // 大文件跳过（预渲染卡已覆盖已索引定义）。
        if language == "php" && doc.text.len() > crate::app::LARGE_FILE_BYTES {
            return None;
        }
        if crate::support::text::byte_before_dollar(&doc.text, word.start) {
            // 变量词：先试同文件的属性/参数声明（`function f(string $name)` 悬停
            // `$name` 出声明卡）；纯局部变量没有声明概念，静默放弃——
            // extract_one_symbol 有 512KB 扫描窗与每符号缓存，代价与普通悬停同级。
            if language == "php" && self.extract_one_symbol(&word.name, &doc.path, &doc.text) {
                let hits = self.facts.borrow().defs_of(&word.name);
                if let Some(fact) = hits.first() {
                    return Some(crate::content::card::render_source_block(
                        &fact.container,
                        &fact.definition,
                        &fact.relative,
                        &fact.path,
                        language,
                    ));
                }
            }
            return None;
        }
        // 掩码走缓存：全文定义扫描每次悬停都要掩码一遍，同文本只该算一次。
        let definition = if language == "php" {
            let masked = self.cached_masked(&doc.text);
            crate::parse::source_docs::extract_definition_for_masked(&doc.text, &masked, &word.name, language)?
        } else {
            crate::parse::source_docs::extract_definition_for(&doc.text, &word.name, language)?
        };
        Some(crate::content::card::render_source_block(&container, &definition, &doc.path, &doc.path, language))
    }
}

impl HoverProvider for ChinesePhpDocument {
    fn hover(&mut self, doc: &Document, at: Position) -> Option<Hover> {
        // 非 PHP 语言直接交还 IDE 原生能力（LSP hover）。
        if doc.language != "php" { return None; }
        if doc.text.len() > MAX_DOCUMENT { return None; }
        // 光标落在注解上时优先给注解卡片（比函数/符号卡片更具体）。
        if doc.language == "php"
            && let Some(hover) = self.annotation_hover(doc, at) {
                return Some(hover);
            }
        let hide_lsp = self.hide_lsp();
        if doc.language == "php" {
            // 大文件跳过分词（1.3MB 实测分词 5~6ms，wasm 翻倍）：走行/列回退解析，
            // 缓存分词只给中小文件（0.5.27「还是慢」排查）。
            let offset = text::offset(&doc.text, at);
            let analysis = if doc.text.len() > crate::app::LARGE_FILE_BYTES {
                call::analyze(&doc.text, at.line, at.character)
            } else {
                let tokens = self.cached_tokens(doc);
                match offset {
                    Some(off) => call::analyze_at(&doc.text, off, &tokens),
                    None => call::analyze(&doc.text, at.line, at.character),
                }
            };
            if let Some(call) = &analysis.call {
                let usages = self.usages_cached(&doc.path, &call.name);
                if let Some(markdown) = docs::pick_content(
                    &call.name,
                    docs::document_for(&call.name),
                    docs::original_for(&call.name),
                    hide_lsp,
                    docs::is_builtin(&call.name),
                    usages.as_deref(),
                ) {
                    let markdown = crate::app::fit_markdown(markdown);
                    return Some(Hover::new(markdown).range(Range {
                        start: text::position(&doc.text, call.start),
                        end: text::position(&doc.text, call.end),
                    }));
                }
            }
            let word = analysis.word.as_ref()?;
            // 内置常量（大小写敏感）在函数表未命中时兜底。
            if docs::is_constant(&word.name) {
                let usages = self.usages_cached(&doc.path, &word.name);
                if let Some(markdown) = docs::constant_content(&word.name, hide_lsp, usages.as_deref()) {
                    let markdown = crate::app::fit_markdown(markdown);
                    return Some(Hover::new(markdown).range(Range {
                        start: text::position(&doc.text, word.start),
                        end: text::position(&doc.text, word.end),
                    }));
                }
            }
            // 超全局变量（$_SERVER 等）：类型维度简卡 + 项目内用法，不受开关限制。
            if analysis.call.is_none() && byte_before_dollar(&doc.text, word.start)
                && let Some(card) = docs::superglobal_card(&word.name) {
                    let markdown = match self.usages_cached(&doc.path, &word.name) {
                        Some(usages) => format!("{card}\n\n{usages}"),
                        None => card,
                    };
                    let markdown = crate::app::fit_markdown(markdown);
                    return Some(Hover::new(markdown).range(Range {
                        start: text::position(&doc.text, word.start),
                        end: text::position(&doc.text, word.end),
                    }));
                }
            if !hide_lsp { return None; }
            if PHP_KEYWORDS.iter().any(|keyword| word.name.eq_ignore_ascii_case(keyword)) {
                return None;
            }
            return self.hover_to(doc, word, "php");
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::Range;

    fn document(language: &str, source: &str) -> Document {
        Document { language: language.into(), text: source.into(), ..Document::default() }
    }

    #[test]
    fn builtin_construct_empty_gets_chinese_card() {
        // 0.5.24 用户实录：empty 有中译却回退到 LSP 英文卡——关键字护栏挡掉了手册卡。
        let mock = openidea_plugin::mock::MockHost::install()
            .with_capabilities(&["project.read", "events"]);
        let mut app = ChinesePhpDocument::default();
        let doc = Document {
            path: "/project/a.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\n$x = empty($y);\n".into(),
        };
        let at = Position::new(1, 5); // `empty` 词中
        let hover = app.hover(&doc, at).expect("empty 应出卡");
        assert!(hover.markdown.contains("检查变量是否为空") || hover.markdown.contains("说明"), "{}", hover.markdown);
        assert!(!hover.markdown.contains("no source declaration"), "不得是构造占位文案");
        drop(mock);
    }

    #[test]
    fn cross_file_hover_hits_prerendered_card() {
        // UX 契约：索引期预渲染后，跨文件 hover 首见即完整（零远程、零降级）。
        use openidea_plugin::indexing::DocumentIndexer;
        let mock = openidea_plugin::mock::MockHost::install()
            .with_capabilities(&["project.read", "events"]);
        let mut app = ChinesePhpDocument::default();
        let def_text = "<?php\n/** 发验证码。 */\nfunction legacySend() {}\n";
        let idx = openidea_plugin::indexing::Document {
            path: "/project/src/Legacy.php".into(),
            text: def_text.into(),
            symbols: vec![openidea_plugin::indexing::Symbol {
                name: "legacySend".into(),
                kind: "function".into(),
                container: None,
                range: openidea_plugin::Range::new(Position::new(2, 0), Position::new(2, 10)),
            }],
        };
        app.mark_hot("/project/src/Legacy.php"); // 冷热分流：打开中的文件才建索引
        app.index(&idx);
        let doc = Document {
            path: "/project/use.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nlegacySend();\n".into(),
        };
        let word = call::Call { name: "legacySend".into(), start: 6, end: 16 };
        let card = app.source_card(&doc, &word, "php").expect("跨文件 hover 首见应完整");
        assert!(card.contains("发验证码"), "{card}");
        assert!(card.contains("Legacy.php"), "{card}");
        drop(mock);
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
}
