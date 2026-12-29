//! 源码卡片渲染：容器名 → 签名围栏 → 分隔线 → 一句话标题 → 参数速览 → 来源。

use crate::parse::source_docs;
use crate::support::text::file_uri_at;

/// 去掉签名末尾的行注释（引号外的 `// …`）再判断语句形态——
/// `const X = 'v'; // 说明` 的 `;` 在注释前，直接 `ends_with(';')` 会漏判，
/// 导致卡片围栏把 ` {}` 追加进注释里（渲染出 `// 说明 {}` 这种坏 PHP）。
fn strip_trailing_line_comment(sig: &str) -> &str {
    let bytes = sig.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let Some(&b) = bytes.get(i) else { break };
        match quote {
            Some(q) => {
                if b == b'\\' {
                    i += 2;
                    continue;
                }
                if b == q {
                    quote = None;
                }
            }
            None => {
                if b == b'\'' || b == b'"' {
                    quote = Some(b);
                } else if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
                    return sig[..i].trim_end();
                }
            }
        }
        i += 1;
    }
    sig.trim_end()
}

/// 源码悬浮的卡片布局。`absolute` 必须是绝对路径（相对路径拼出的 file:// 链接无效）；
/// `at_line` 为定义所在 0-based 行号，给定时来源链接带 `#L行` 定位（点击直达定义行）。
pub fn render_source_block(
    container: &Option<String>,
    definition: &source_docs::Definition,
    relative: &str,
    absolute: &str,
    language: &str,
    at_line: Option<u32>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(container) = container.as_deref().filter(|c| !c.is_empty()) {
        parts.push(format!("**`{container}`**"));
    }
    // 围栏按语言高亮：PHP 需 <?php 触发解析；语句型签名（const/define/case/属性）
    // 本身以 `;` 收尾或是语句形态，补 ` {}` 反而是错误 PHP；Python 签名补 `...` 函数体。
    let body = match language {
        "php" => {
            let sig = strip_trailing_line_comment(definition.signature.trim_end());
            if sig.ends_with(';') || sig.starts_with("define(") || sig.starts_with("case ") || sig.starts_with('$') {
                format!("<?php\n{}", definition.signature.trim_end())
            } else {
                format!("<?php\n{} {{}}", definition.signature.trim_end())
            }
        }
        "python" => {
            let signature = definition.signature.trim_end();
            if signature.ends_with(':') { format!("{signature} ...") } else { format!("{signature}: ...") }
        }
        _ => format!("{} {{}}", definition.signature),
    };
    parts.push(format!("```{language}\n{body}\n```"));
    parts.push("---".to_string());
    if let Some(message) = &definition.deprecated {
        let line = if message.is_empty() { "**已弃用**".to_string() } else { format!("**已弃用**：{message}") };
        parts.push(line);
    }
    if let Some(doc) = &definition.doc {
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
    parts.push(format!("来源：[`{relative}`]({})", file_uri_at(absolute, at_line)));
    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::source_docs::{Definition, DocComment};

    #[test]
    fn source_card_includes_full_doc_comments() {
        let definition = Definition {
            signature: "function apiReturn(array $data = []): Response".to_string(),
            doc: Some(DocComment {
                summary: "接口统一返回".to_string(),
                params: vec![
                    ("array $data".to_string(), "返回数据".to_string()),
                    ("int $code".to_string(), String::new()),
                ],
                returns: Some(("Response".to_string(), "响应体".to_string())),
                extra: vec!["@see apiOk()".to_string()],
            }),
            deprecated: None,
        };
        let rendered = render_source_block(
            &Some("app\\functions".to_string()), &definition, "app/functions.php", "D:/proj/app/functions.php", "php", None);
        assert!(rendered.starts_with("**`app\\functions`**"));
        assert!(rendered.contains("```php\n<?php\nfunction apiReturn(array $data = []): Response {}\n```"));
        assert!(rendered.contains("**接口统一返回**"));
        assert!(rendered.contains("### 参数\n\n- `array $data`：返回数据\n- `int $code`"));
        assert!(rendered.contains("### 返回值\n\n返回 `Response`：响应体"));
        assert!(rendered.contains("- @see apiOk()"));
        assert!(rendered.contains("来源：[`app/functions.php`](file:///D:/proj/app/functions.php)"));
    }

    #[test]
    fn source_link_carries_line_anchor_when_given() {
        // 来源链接契约（0.6.4）：给定定义行时链接带 `#L行`（1-based），点击直达定义行。
        let definition = Definition {
            signature: "function helper()".to_string(),
            doc: None,
            deprecated: None,
        };
        let rendered = render_source_block(&None, &definition, "src/a.php", "D:/proj/src/a.php", "php", Some(4));
        assert!(rendered.contains("](file:///D:/proj/src/a.php#L5)"), "{rendered}");
    }

    #[test]
    fn source_card_without_descriptions_omits_detail_sections() {
        let definition = Definition {
            signature: "function helper()".to_string(),
            doc: Some(DocComment {
                summary: String::new(),
                params: vec![("mixed $x".to_string(), String::new())],
                returns: None,
                extra: vec![],
            }),
            deprecated: None,
        };
        let rendered = render_source_block(&None, &definition, "a.php", "D:/proj/a.php", "php", None);
        assert!(!rendered.contains("### 参数"));
        assert!(!rendered.contains("### 返回值"));
        assert!(rendered.contains("参数：`mixed $x`"));
    }

    #[test]
    fn source_card_const_with_trailing_comment_no_braces_appended() {
        // 真实项目抓到的渲染 bug：`const X = 'v'; // 说明` 曾被追加 ` {}`，
        // 渲染成 `// 说明 {}`（坏 PHP）。`;` 在行尾注释之前，不得再补花括号。
        let definition = Definition {
            signature: "public const SUB_EVENT = 'TEAM_17';           // 订单修改通知".to_string(),
            doc: None,
            deprecated: None,
        };
        let rendered = render_source_block(&Some("PushModel".to_string()), &definition, "PushModel.php", "D:/p/PushModel.php", "php", None);
        assert!(rendered.contains("public const SUB_EVENT = 'TEAM_17';           // 订单修改通知"), "{rendered}");
        assert!(!rendered.contains("订单修改通知 {}"), "不得把 ` {{}}` 追加进注释：{}", rendered);
    }

    #[test]
    fn source_card_marks_deprecated_definitions() {
        let definition = Definition {
            signature: "function legacySend()".to_string(),
            doc: None,
            deprecated: Some("用 newSend()".to_string()),
        };
        let rendered = render_source_block(&None, &definition, "a.php", "D:/proj/a.php", "php", None);
        assert!(rendered.contains("**已弃用**：用 newSend()"), "{rendered}");
        let bare = Definition {
            signature: "function legacySend()".to_string(),
            doc: None,
            deprecated: Some(String::new()),
        };
        let rendered = render_source_block(&None, &bare, "a.php", "D:/proj/a.php", "php", None);
        assert!(rendered.contains("**已弃用**"), "{rendered}");
    }
}
