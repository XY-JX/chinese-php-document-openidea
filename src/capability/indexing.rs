//! `DocumentIndexer`：把源码的定义/引用/别名边交给宿主项目图，
//! 同时回填本地反向图（[`crate::app::NavStore`]），hover 用法段即时首屏。
//!
//! 宿主校验（超限整包拒收）：defs+refs ≤ 4096、aliases ≤ 256、键 ≤ 1024 字节、
//! 输出字节 ≤ 2MB——这里防御性截断，绝不贴线。

use openidea_plugin::indexing::{Document, DocumentIndexer, Edges};

use crate::app::{ChinesePhpDocument, UsageSample};
use crate::parse::nav_edges;

/// 定义 + 引用的总上限（宿主 MAX_EDGES=4096，留出余量）。
const MAX_ANCHORS: usize = 4000;
/// 别名上限（宿主 256）。
const MAX_ALIASES: usize = 240;
/// 行文本展示宽度（与用法卡片一致）。
const LINE_WIDTH: usize = 120;

impl DocumentIndexer for ChinesePhpDocument {
    fn index(&mut self, doc: &Document) -> Edges {
        let mut map = nav_edges::edges_for(&doc.text, &doc.symbols);

        // 防御性截断：先保定义，再截引用；别名单独限量。
        let overflow = map
            .definitions
            .len()
            .saturating_add(map.references.len())
            .saturating_sub(MAX_ANCHORS);
        if overflow > 0 {
            let keep = map.references.len().saturating_sub(overflow);
            map.references.truncate(keep);
            let still = map
                .definitions
                .len()
                .saturating_add(map.references.len())
                .saturating_sub(MAX_ANCHORS);
            if still > 0 {
                let keep = map.definitions.len().saturating_sub(still);
                map.definitions.truncate(keep);
            }
        }
        map.aliases.truncate(MAX_ALIASES);

        // 回填本地反向图（行文本索引时抓，hover 展示不再读文件）。
        let lines: Vec<&str> = doc.text.split('\n').collect();
        let sample = |range: &openidea_plugin::Range| -> UsageSample {
            let idx = range.start.line as usize;
            let raw = lines.get(idx).copied().unwrap_or_default().trim_end_matches('\r').trim();
            UsageSample {
                path: doc.path.clone(),
                line_no: range.start.line + 1,
                line: truncate_line(raw),
            }
        };
        let defs = map
            .definitions
            .iter()
            .map(|(key, range)| (key.clone(), sample(range)))
            .collect();
        let refs = map
            .references
            .iter()
            .map(|(key, range)| (key.clone(), sample(range)))
            .collect();
        self.record_nav(&doc.path, defs, refs);

        let to_anchor = |(key, range): (String, openidea_plugin::Range)| openidea_plugin::indexing::Anchor { key, range };
        Edges {
            definitions: map.definitions.into_iter().map(to_anchor).collect(),
            references: map.references.into_iter().map(to_anchor).collect(),
            aliases: map
                .aliases
                .into_iter()
                .map(|(prefix, target)| openidea_plugin::indexing::Alias { prefix, target })
                .collect(),
            markers: Vec::new(),
        }
    }
}

/// 行文本展示：截断、反引号转义（与 [`crate::content::usages`] 卡片一致）。
fn truncate_line(line: &str) -> String {
    let line = line.replace('`', "'");
    if line.chars().count() <= LINE_WIDTH {
        return line;
    }
    let cut: String = line.chars().take(LINE_WIDTH - 1).collect();
    format!("{cut}…")
}


#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::indexing::Symbol;
    use openidea_plugin::{Position, Range as Rng};

    fn range(line: u32) -> Rng {
        Rng { start: Position::new(line, 0), end: Position::new(line, 1) }
    }

    fn doc(text: &str) -> Document {
        Document {
            path: "/project/a.php".into(),
            text: text.to_string(),
            symbols: vec![
                Symbol { name: "helper".into(), kind: "function".into(), container: None, range: range(1) },
            ],
        }
    }

    #[test]
    fn index_fills_nav_graph_with_line_text() {
        let mut app = ChinesePhpDocument::default();
        let d = doc("<?php\nfunction helper() {}\nhelper(1);\nhelper(2);\n");
        let edges = app.index(&d);
        assert!(edges.definitions.iter().any(|a| a.key == "helper"), "{:?}", edges.definitions);
        assert!(edges.references.iter().any(|a| a.key == "helper"), "{:?}", edges.references);
        assert!(edges.markers.is_empty());
        // 反向图：裸名可反查，行文本已存（hover 不再读文件）。
        let samples = app.nav.borrow().samples_for_name("helper");
        assert!(samples.iter().any(|s| s.line == "helper(1);"), "{samples:?}");
        assert!(samples.iter().any(|s| s.line_no == 3), "{samples:?}");
    }

    #[test]
    fn index_caps_anchors_and_aliases() {
        let mut app = ChinesePhpDocument::default();
        let mut symbols = Vec::new();
        for i in 0..3000 {
            symbols.push(Symbol {
                name: format!("f{i}"),
                kind: "function".into(),
                container: None,
                range: range(0),
            });
        }
        let mut text = String::from("<?php\n");
        for i in 0..3000 {
            text.push_str(&format!("f{i}();\n"));
        }
        let d = Document { path: "/project/big.php".into(), text, symbols };
        let edges = app.index(&d);
        assert!(edges.definitions.len() + edges.references.len() <= MAX_ANCHORS, "{}", edges.definitions.len() + edges.references.len());
        assert!(edges.aliases.len() <= MAX_ALIASES);
    }

    #[test]
    fn truncate_line_caps_width_and_backticks() {
        assert_eq!(truncate_line("a`b"), "a'b");
        let long: String = "x".repeat(200);
        assert!(truncate_line(&long).chars().count() <= LINE_WIDTH);
    }
}
