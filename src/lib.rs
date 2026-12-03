mod call;

use openidea_plugin::hover::{Document, Hover, HoverProvider};
use openidea_plugin::{Error, Invocation, Plugin, Position, Range, register_plugin, text};

const MAX_DOCUMENT: usize = 2 * 1024 * 1024;

// 历史存根数据源已移除。文档表将由 php.net 官方中文译本（php/doc-zh）构建管线
// 重新生成到 data/functions.rs 后恢复 include 嵌入；当前为空表。
static DOCUMENTS: &[(&str, &str)] = &[];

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
        let markdown = document_for(&call.name)?;
        Some(Hover::new(markdown.to_string()).range(Range {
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
    fn hover_ignores_other_languages_unknown_functions_and_strings() {
        let at = Position { line: 0, character: 8 };
        assert!(ChinesePhpDocument.hover(&document("javascript", "<?php strlen('x');"), at).is_none());
        assert!(ChinesePhpDocument.hover(&document("php", "<?php unknown_987();"), at).is_none());
        assert!(ChinesePhpDocument.hover(&document("php", "<?php 'strlen(x)';"), at).is_none());
    }
}
