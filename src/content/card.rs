//! 源码卡片渲染：容器名 → 签名围栏 → 分隔线 → 一句话标题 → 参数速览 → 来源。

use crate::parse::source_docs;
use crate::support::text::file_uri;

/// 源码悬浮的卡片布局。
pub fn render_source_block(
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
    parts.push(format!("来源：[`{relative}`]({})", file_uri(absolute)));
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
            &Some("app\\functions".to_string()), &definition, "app/functions.php", "D:/proj/app/functions.php", "php");
        assert!(rendered.starts_with("**`app\\functions`**"));
        assert!(rendered.contains("```php\n<?php\nfunction apiReturn(array $data = []): Response {}\n```"));
        assert!(rendered.contains("**接口统一返回**"));
        assert!(rendered.contains("### 参数\n\n- `array $data`：返回数据\n- `int $code`"));
        assert!(rendered.contains("### 返回值\n\n返回 `Response`：响应体"));
        assert!(rendered.contains("- @see apiOk()"));
        assert!(rendered.contains("来源：[`app/functions.php`](file:///D:/proj/app/functions.php)"));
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
        let rendered = render_source_block(&None, &definition, "a.php", "D:/proj/a.php", "php");
        assert!(!rendered.contains("### 参数"));
        assert!(!rendered.contains("### 返回值"));
        assert!(rendered.contains("参数：`mixed $x`"));
    }

    #[test]
    fn source_card_marks_deprecated_definitions() {
        let definition = Definition {
            signature: "function legacySend()".to_string(),
            doc: None,
            deprecated: Some("用 newSend()".to_string()),
        };
        let rendered = render_source_block(&None, &definition, "a.php", "D:/proj/a.php", "php");
        assert!(rendered.contains("**已弃用**：用 newSend()"), "{rendered}");
        let bare = Definition {
            signature: "function legacySend()".to_string(),
            doc: None,
            deprecated: Some(String::new()),
        };
        let rendered = render_source_block(&None, &bare, "a.php", "D:/proj/a.php", "php");
        assert!(rendered.contains("**已弃用**"), "{rendered}");
    }
}
