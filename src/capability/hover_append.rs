//! hover-append 延迟中文增强（API 1.24）：官方对该 provider 的定位即
//! 「可能超出编辑路径预算的工作，比如翻译文档」。原始鼠标 tooltip 出现后才被调用，
//! 不受 50ms 编辑路径预算——主 hover 的中文文档照常即时出（卖点不变），这里只做兜底：
//! 当语言服务器的 hover 是英文原文而内置函数有中文文档时，延迟追加中文段。
//!
//! 需 `code.semantics` 可选能力 + 可信项目才被宿主调用；未授权时主功能不受影响。

use openidea_plugin::hover_append::{HoverAppendProvider, HoverDocumentation};

use crate::app::ChinesePhpDocument;

/// 追加段上限：宿主对返回值限 16 KiB，留出余量。
const APPEND_MAX_BYTES: usize = 15 * 1024;

/// hover 文本里是否已含中文文档特征（我们的卡片标题）——已含则不重复追加。
fn already_has_chinese_doc(value: &str) -> bool {
    value.contains("参数速览") || value.contains("### 参数") || value.contains("官方中文手册") || value.contains("中文文档")
}

/// 从语言服务器 hover 的 markdown 里提取候选内置函数名：
/// 扫描标识符词（`function` 关键字取其后一名），后随 `(` 视为调用/签名形态；
/// 返回第一个内置文档表命中的名字。
#[allow(clippy::indexing_slicing)] // 手写字节游标：循环不变量保证切片边界在词法扫描内
fn builtin_name_in_hover(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut candidates: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            let mut j = i;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            let word = &value[start..j];
            let (name, mut after) = if word.eq_ignore_ascii_case("function") {
                // `function name(`：跳过空白取后一个标识符
                let mut k = j;
                while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                    k += 1;
                }
                let ns = k;
                while k < bytes.len() && (bytes[k].is_ascii_alphanumeric() || bytes[k] == b'_') {
                    k += 1;
                }
                (&value[ns..k], k)
            } else {
                (word, j)
            };
            while after < bytes.len() && bytes[after].is_ascii_whitespace() {
                after += 1;
            }
            if after < bytes.len() && bytes[after] == b'(' && !name.is_empty() && name.len() <= 64 {
                candidates.push(name.to_string());
            }
            i = j.max(start + 1);
        } else {
            i += 1;
        }
    }
    candidates
        .into_iter()
        .find(|name| crate::content::docs::is_builtin(name) && crate::content::docs::document_for(name).is_some())
}

/// 内置函数中文文档段（与 `show-doc` 命令同源内容）。
fn chinese_doc_section(name: &str) -> Option<String> {
    let zh = crate::content::docs::document_for(name)?;
    let en = crate::content::docs::original_for(name);
    let card = crate::content::docs::pick_content(name, Some(zh), en, true, true, None)?;
    let mut out = format!("\n\n---\n\n### 中文文档补充（{name}）\n\n{card}");
    if out.len() > APPEND_MAX_BYTES {
        let mut cut = APPEND_MAX_BYTES;
        while cut > 0 && !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
    }
    Some(out)
}

impl HoverAppendProvider for ChinesePhpDocument {
    fn append_hover(&mut self, doc: &HoverDocumentation) -> Option<String> {
        // 只处理 PHP 文档的 markdown 悬停；纯文本与已含中文的不追加。
        if doc.language != "php" || doc.kind != "markdown" {
            return None;
        }
        if already_has_chinese_doc(&doc.value) {
            return None;
        }
        let name = builtin_name_in_hover(&doc.value)?;
        chinese_doc_section(&name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(value: &str) -> HoverDocumentation {
        HoverDocumentation { language: "php".into(), kind: "markdown".into(), value: value.into() }
    }

    #[test]
    fn appends_chinese_doc_for_english_builtin_hover() {
        // 英文原文悬停 → 追加中文文档段（strlen 在内置表里）
        let mut app = ChinesePhpDocument::default();
        let out = app.append_hover(&doc("```php\nstrlen(string $string): int\n```\n\nReturns the length of the string."));
        let out = out.expect("strlen 英文悬停应追加中文文档");
        assert!(out.contains("中文文档补充"), "{}", out);
    }

    #[test]
    fn skips_when_chinese_already_present_or_not_builtin() {
        let mut app = ChinesePhpDocument::default();
        // 已含中文特征 → 不重复追加
        assert!(app.append_hover(&doc("### 参数速览\nstrlen(string $string): int")).is_none());
        // 非内置符号 → 不追加
        assert!(app.append_hover(&doc("```php\nmyCustomFunc(): void\n```")).is_none());
        // 非 PHP / 非 markdown → 不追加
        let mut d = doc("strlen(string $string): int");
        d.language = "python".into();
        assert!(app.append_hover(&d).is_none());
    }

    #[test]
    fn extracts_name_from_function_signature() {
        assert_eq!(builtin_name_in_hover("```php\nfunction strlen(string $string): int\n```").as_deref(), Some("strlen"));
    }
}
