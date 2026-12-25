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

        // 掩码一次、逐调用点共享：行内提示是逐键触发的热路径，每个未知调用点
        // 都全文掩码一遍是纯浪费；行扫描仍逐点做（新敲的定义立即可见）。
        let masked = self.cached_masked(&doc.text);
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
                // PHP 关键字（function/fn/array 等）不是被调名。
                if crate::app::PHP_KEYWORDS.iter().any(|k| name.eq_ignore_ascii_case(k)) {
                    return true;
                }
                // 函数/方法声明不是调用：`function saveLog($scene)` 的形参位
                // 不出参数名提示（0.5.28 用户实测「图二没有正常展示」的根因）。
                if is_declaration_site(&doc.text, name_end) {
                    return true;
                }
                if let Some(h) = hints_for_call(self, doc, name, paren, &masked) {
                    hints.extend(h);
                }
            }
            true
        });
        self.inlay_remember(&doc.path, doc.version, range, &hints);
        hints
    }
}

/// 名字位置是否处于函数/方法声明（`function name(` / `function &name(`）。
fn is_declaration_site(text: &str, name_start: usize) -> bool {
    let bytes = text.as_bytes();
    let mut i = name_start.min(bytes.len());
    while i > 0 && bytes.get(i - 1).is_some_and(|b| b.is_ascii_whitespace()) {
        i -= 1;
    }
    if i > 0 && bytes.get(i - 1) == Some(&b'&') {
        i -= 1;
        while i > 0 && bytes.get(i - 1).is_some_and(|b| b.is_ascii_whitespace()) {
            i -= 1;
        }
    }
    let end = i;
    let mut s = i;
    while s > 0 && bytes.get(s - 1).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') {
        s -= 1;
    }
    text.get(s..end).is_some_and(|w| w.eq_ignore_ascii_case("function"))
}

/// 为单个调用点生成参数名提示。
fn hints_for_call(
    app: &crate::app::ChinesePhpDocument,
    doc: &Document,
    name: &str,
    open_paren: usize,
    masked: &str,
) -> Option<Vec<InlayHint>> {
    // 1. 内置函数文档表；2. 项目自定义函数定义（带缓存：逐键触发的热路径）。
    // 自定义函数用调用方传入的共享掩码做定义行查找——行扫描逐点新鲜，
    // 掩码不再逐点重算。
    let info = crate::content::docs::document_for(name)
        .or_else(|| crate::content::docs::original_for(name))
        .and_then(signature::parse_signature)
        .or_else(|| {
            crate::parse::source_docs::extract_definition_for_masked(&doc.text, masked, name, "php")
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
        let app = crate::app::ChinesePhpDocument::default();
        let masked = crate::parse::decl_scan::mask_comments_and_strings(&doc.text);
        let h = hints_for_call(&app, &doc, "strpos", open, &masked);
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

    #[test]
    fn no_hints_inside_function_declaration() {
        // 用户实测（qolai common.php）：`function saveLog($scene = …)` 的声明形参位
        // 曾渲染出 `scene:` 提示——声明不是调用，不得提示。
        let _mock = MockHost::install();
        let mut plugin = crate::app::ChinesePhpDocument::default();
        let doc = document("<?php\nfunction saveLog($scene = '结束时写日志') {\n    CommonService::saveLog($scene);\n}\nsaveLog('x');\n");
        let full = Range {
            start: Position { line: 0, character: 0 },
            end: Position { line: 4, character: 0 },
        };
        let hints = plugin.inlay_hints(&doc, full);
        // 调用点应有 scene: 提示（第2行静态调用、第3行裸调用都是合法调用位）；
        // 声明行（第1行）内不得有提示
        assert!(hints.iter().any(|h| h.label.contains("scene") && (h.position.line == 2 || h.position.line == 3)),
            "调用点应有 scene 提示：{:?}", hints.iter().map(|h| (&h.label, h.position.line)).collect::<Vec<_>>());
        assert!(hints.iter().all(|h| h.position.line != 1),
            "声明形参位不得有提示：{:?}", hints.iter().map(|h| (&h.label, h.position.line)).collect::<Vec<_>>());
    }

    #[test]
    fn no_hints_on_closures_and_arrow_functions() {
        // 匿名函数/箭头函数/捕获列表不是调用：`function ($x) use ($y) {}`、
        // `fn($x) => $x`、`use ($y)` 的形参位都不得出参数提示。
        let _mock = MockHost::install();
        let mut plugin = crate::app::ChinesePhpDocument::default();
        let doc = document("<?php\n$f = function ($x) use ($y) { return $x + $y; };\n$g = fn($n) => $n * 2;\n");
        let full = Range {
            start: Position { line: 0, character: 0 },
            end: Position { line: 3, character: 0 },
        };
        let hints = plugin.inlay_hints(&doc, full);
        assert!(hints.is_empty(),
            "闭包/箭头函数的形参与捕获位不得有提示：{:?}", hints.iter().map(|h| (&h.label, h.position.line)).collect::<Vec<_>>());
    }
}
