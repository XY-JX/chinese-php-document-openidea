//! 行内提示：内置函数调用处显示中文参数名。
//!
//! `strpos($a, $b)` → `strpos(→haystack: $a, →needle: $b)`

use openidea_plugin::inlay_hints::{InlayHint, InlayKind, InlayHints};
use openidea_plugin::providers::Document;
#[allow(unused_imports)]
use openidea_plugin::{Position, Range, text};

use openidea_plugin::host;

use crate::content::signature;

impl InlayHints for crate::app::ChinesePhpDocument {
    fn inlay_hints(&mut self, doc: &Document, range: Range) -> Vec<InlayHint> {
        if doc.language != "php" { return Vec::new(); }
        if doc.text.len() > crate::app::MAX_DOCUMENT { return Vec::new(); }
        // 大文件降档：数据/生成文件里的参数名提示是噪声，逐调用点换算也不便宜。
        if doc.text.len() > crate::app::LARGE_FILE_BYTES { return Vec::new(); }
        // 「显示行内参数名提示」关闭时不渲染
        if !host::setting_bool(crate::app::SETTING_INLAY).unwrap_or(true) {
            return Vec::new();
        }
        // 输入去抖：同版本同视窗短路 + 250ms 键入爆发期回缓存；滚动换视窗立即重算。
        if let Some(hit) = self.inlay_debounced(&doc.path, doc.version, range) {
            return hit;
        }
        let start = text::offset(&doc.text, range.start).unwrap_or(0);
        let end = text::offset(&doc.text, range.end).unwrap_or(doc.text.len());
        let (lo, hi) = if start <= end { (start, end) } else { (end, start) };

        let mut hints = Vec::new();
        // 只扫代码区，跳过字符串/注释/heredoc，避免误报
        crate::support::text::for_each_call_paren(doc.text.get(..hi.min(doc.text.len())).unwrap_or_default(), |paren| {
            if paren < lo {
                return true;
            }
            let b = doc.text.as_bytes();
            let name_end = crate::support::text::word_start_before(b, paren);
            if name_end < paren {
                let name = doc.text.get(name_end..paren).unwrap_or_default();
                if let Some(h) = hints_for_call(self, doc, name, paren) {
                    hints.extend(h);
                }
            }
            true
        });
        self.inlay_remember(&doc.path, doc.version, range, &hints);
        hints
    }
}

/// 为单个调用点生成参数名提示。
fn hints_for_call(
    app: &crate::app::ChinesePhpDocument,
    doc: &Document,
    name: &str,
    open_paren: usize,
) -> Option<Vec<InlayHint>> {
    // 1. 内置函数文档表；2. 项目自定义函数定义（带缓存：逐键触发的热路径）
    let info = crate::content::docs::document_for(name)
        .or_else(|| crate::content::docs::original_for(name))
        .and_then(signature::parse_signature)
        .or_else(|| {
            crate::parse::source_docs::extract_definition_for(&doc.text, name, "php")
                .or_else(|| app.definition_cached(&doc.path, name, None))
                .and_then(|d| signature::parse_signature_line(&d.signature))
        })?;
    if info.params.is_empty() { return None; }
    let offsets = signature::arg_start_offsets(&doc.text, open_paren);
    if offsets.is_empty() { return None; }
    let mut hints = Vec::new();
    for (idx, &off) in offsets.iter().enumerate() {
        if idx >= info.params.len() { break; }
        // 空参数（调用点没传）不提示
        let next = offsets.get(idx + 1).copied().unwrap_or_else(|| {
            doc.text.get(off..).and_then(|s| s.find(')')).map(|r| off + r).unwrap_or(off)
        });
        if next <= off { continue; }
        let arg = doc.text.get(off..next).unwrap_or_default().trim();
        if arg.is_empty() { continue; }
        let Some(param) = info.params.get(idx) else { break };
        // 提示放在参数起始处：→name:
        let pos = text::position(&doc.text, off);
        hints.push(
            InlayHint::new(pos, format!("{}:", param.name))
                .kind(InlayKind::Parameter)
                .tooltip({
                    let mut tip = if param.type_hint.is_empty() {
                        format!("`{}`", param.name)
                    } else {
                        format!("`{} ${}`", param.type_hint, param.name)
                    };
                    if let Some(d) = &param.default {
                        tip.push_str(&format!(" = {d}"));
                    } else if param.optional {
                        tip.push_str("（可选）");
                    }
                    tip
                })
                .padding_right(),
        );
    }
    if hints.is_empty() { None } else { Some(hints) }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing)] // 测试断言的固定下标（提示取 [0]）
    use super::*;
    use openidea_plugin::mock::MockHost;

    fn document(source: &str) -> Document {
        Document { language: "php".into(), text: source.into(), ..Document::default() }
    }

    #[test]
    fn hints_for_call_direct() {
        let _mock = MockHost::install();
        let src = "<?php\n$result = strpos($a, $b);\n";
        let doc = document(src);
        let open = doc.text.find('(').unwrap();
        let h = hints_for_call(&crate::app::ChinesePhpDocument::default(), &doc, "strpos", open);
        assert!(h.is_some(), "hints_for_call 应返回提示");
        assert_eq!(h.unwrap().len(), 2);
    }

    #[test]
    fn shows_param_names_for_builtin_call() {
        let _mock = MockHost::install();
        let mut plugin = crate::app::ChinesePhpDocument::default();
        let doc = document("<?php\n$result = strpos($a, $b);\n");
        let full = Range {
            start: Position { line: 0, character: 0 },
            end: Position { line: 2, character: 0 },
        };
        let hints = plugin.inlay_hints(&doc, full);
        let labels: Vec<&str> = hints.iter().map(|h| h.label.as_str()).collect();
        assert!(labels.iter().any(|l| l.contains("haystack")), "{labels:?}");
        assert!(labels.iter().any(|l| l.contains("needle")), "{labels:?}");
    }

    /// 对抗性边界：行内提示的各种调用形态。
    #[test]
    fn inlay_respects_off_switch() {
        let mock = MockHost::install();
        let mut plugin = crate::app::ChinesePhpDocument::default();
        let doc = document("<?php\nstrpos($a, $b);\n");
        let full = Range { start: Position { line: 0, character: 0 }, end: Position { line: 2, character: 0 } };
        // 默认开启：有提示
        assert!(!plugin.inlay_hints(&doc, full).is_empty());
        // 关闭开关：无提示
        mock.set_setting(crate::app::SETTING_INLAY, "false");
        assert!(plugin.inlay_hints(&doc, full).is_empty(), "关闭后不应有行内提示");
    }

    #[test]
    fn edge_nested_call_hints() {
        let _mock = MockHost::install();
        let mut plugin = crate::app::ChinesePhpDocument::default();
        let doc = document("<?php\nfoo(strpos($a, $b), 3);\n");
        let full = Range { start: Position { line: 0, character: 0 }, end: Position { line: 2, character: 0 } };
        let hints = plugin.inlay_hints(&doc, full);
        let labels: Vec<&str> = hints.iter().map(|h| h.label.as_str()).collect();
        // 内层 strpos 的参数应有提示，外层 foo 是未知函数无提示
        assert!(labels.iter().any(|l| l.contains("haystack")), "{labels:?}");
        assert!(labels.iter().any(|l| l.contains("needle")), "{labels:?}");
    }

    #[test]
    fn edge_static_method_call() {
        let _mock = MockHost::install();
        let mut plugin = crate::app::ChinesePhpDocument::default();
        let doc = document("<?php\nFoo::strpos($a, $b);\n");
        let full = Range { start: Position { line: 0, character: 0 }, end: Position { line: 2, character: 0 } };
        let hints = plugin.inlay_hints(&doc, full);
        let labels: Vec<&str> = hints.iter().map(|h| h.label.as_str()).collect();
        assert!(labels.iter().any(|l| l.contains("haystack")), "{labels:?}");
    }

    #[test]
    fn edge_fewer_args_than_params_still_hints() {
        let _mock = MockHost::install();
        let mut plugin = crate::app::ChinesePhpDocument::default();
        let doc = document("<?php\nstrpos($a);\n");
        let full = Range { start: Position { line: 0, character: 0 }, end: Position { line: 2, character: 0 } };
        let hints = plugin.inlay_hints(&doc, full);
        assert_eq!(hints.len(), 1);
        assert!(hints[0].label.contains("haystack"));
    }

    #[test]
    fn no_hints_for_unknown_function() {
        let _mock = MockHost::install();
        let mut plugin = crate::app::ChinesePhpDocument::default();
        let doc = document("<?php\nunknown_fn($a, $b);\n");
        let full = Range {
            start: Position { line: 0, character: 0 },
            end: Position { line: 2, character: 0 },
        };
        assert!(plugin.inlay_hints(&doc, full).is_empty());
    }
}
