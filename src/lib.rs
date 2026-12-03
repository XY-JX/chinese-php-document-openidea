mod call;

use openidea_plugin::hover::{Document, Hover, HoverProvider};
use openidea_plugin::{Error, Invocation, Plugin, Position, Range, register_plugin, text};

// 由 Node 构建器从 php/doc-zh 官方中文译本生成静态有序表，避免首次 Hover 解析整份 JSON。
include!("../data/functions.rs");

const MAX_DOCUMENT: usize = 2 * 1024 * 1024;
const MAX_MARKDOWN: usize = 60 * 1024;
const ATTRIBUTION: &str = "\n\n---\nPHP 手册中文译本 · PHP Documentation Group 与中文翻译小组（CC BY 3.0+）\n\n内容取自官方仓库 php/doc-zh 的对应函数页；签名与行为以当前官方手册为准。";

#[derive(Default)]
struct ChinesePhpDocument;

impl Plugin for ChinesePhpDocument {
    fn run_command(&mut self, id: &str, _: &Invocation, _: Option<&str>) -> Result<Option<String>, Error> {
        Err(Error::NotFound(id.into()))
    }
}

fn document_for(name: &str) -> Option<&'static str> {
    let at = DOCUMENTS.binary_search_by_key(&name, |(key, _)| *key).ok()?;
    Some(DOCUMENTS[at].1)
}

impl HoverProvider for ChinesePhpDocument {
    fn hover(&mut self, doc: &Document, at: Position) -> Option<Hover> {
        if doc.language != "php" || doc.text.len() > MAX_DOCUMENT { return None; }
        let call = call::function_at(&doc.text, at.line, at.character)?;
        let description = document_for(&call.name)?;
        let markdown = format!("{description}{ATTRIBUTION}");
        if markdown.len() > MAX_MARKDOWN { return None; }
        Some(Hover::new(markdown).range(Range {
            start: text::position(&doc.text, call.start),
            end: text::position(&doc.text, call.end),
        }))
    }
}

register_plugin!(ChinesePhpDocument, hover);

#[cfg(test)]
mod tests {
    use super::*;

    fn document(language: &str, source: &str) -> Document {
        Document { language: language.into(), text: source.into(), ..Document::default() }
    }

    #[test]
    fn generated_table_is_nonempty_sorted_and_bounded() {
        assert!(DOCUMENTS.len() >= 5);
        assert!(DOCUMENTS.windows(2).all(|pair| pair[0].0 < pair[1].0));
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
        }
        assert!(document_for("not_a_real_php_builtin_987654").is_none());
    }

    #[test]
    fn hover_returns_name_range_and_attribution() {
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
        let at = Position { line: 0, character: 8 };
        assert!(ChinesePhpDocument.hover(&document("javascript", "<?php strlen('x');"), at).is_none());
        assert!(ChinesePhpDocument.hover(&document("php", "<?php unknown_987();"), at).is_none());
        assert!(ChinesePhpDocument.hover(&document("php", "<?php 'strlen(x)';"), at).is_none());
    }
}
