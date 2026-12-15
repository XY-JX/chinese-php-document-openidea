//! 注解导入辅助。
//!
//! 注解类的定位按需走项目符号索引（见 `app.rs` 的类解析缓存），
//! 这里只管「导入注解」quick fix 与补全的 `use` 编辑。

use openidea_plugin::TextEdit;

use crate::parse::php_scan;
use crate::support::text::{byte_range, insert_edit};

/// 一条 `use` 文本编辑，插在安全插入点（开放标签/declare/namespace/已有 use 之后）。
/// 无安全插入点（如文件里没有 PHP 开放标签）时返回 `None`，调用方应拒绝生成该编辑。
pub fn import_edit(text: &str, file: &php_scan::PhpScan, statement: &str) -> Option<TextEdit> {
    let at = file.import_at?;
    Some(insert_edit(text, at, &format!("\n{statement}")))
}

/// 这个名字还需要补 `use` 吗？写了全名、已导入、或就在当前命名空间下的不算。
pub fn needs_import(file: &php_scan::PhpScan, name: &str, fqn: &str) -> bool {
    if php_scan::is_imported(file, fqn) || name.starts_with('\\') {
        return false;
    }
    if !name.contains('\\') {
        match file.namespace.as_deref() {
            Some(ns) if !ns.is_empty() => {
                if format!("{ns}\\{name}").eq_ignore_ascii_case(fqn) {
                    return false;
                }
            }
            _ => {
                if name.eq_ignore_ascii_case(fqn) {
                    return false;
                }
            }
        }
    }
    true
}

/// 「导入注解」quick fix 的编辑：需要时补一条 `use`；短名被占用时改成别名。
pub fn quickfix_edits(
    text: &str,
    file: &php_scan::PhpScan,
    annotation: &php_scan::DocTag,
    fqn: &str,
) -> Vec<TextEdit> {
    let plan = php_scan::plan_import(file, fqn);
    let mut edits = Vec::new();
    if needs_import(file, &annotation.name, fqn) {
        // 需要导入但找不到安全插入点：拒绝整个修复，避免把 use 写到 PHP 块外。
        let Some(statement) = plan.statement else {
            return edits;
        };
        let Some(edit) = import_edit(text, file, &statement) else {
            return Vec::new();
        };
        edits.push(edit);
    }
    if !plan.insert_text.eq_ignore_ascii_case(&annotation.name) {
        edits.push(TextEdit {
            range: byte_range(text, annotation.start, annotation.end),
            text: plan.insert_text,
        });
    }
    edits
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 把 TextEdit（UTF-16 列）应用回源码，模拟编辑器接受补全/修复后的文本。
    fn apply_edits(text: &str, edits: &[TextEdit]) -> String {
        use openidea_plugin::text::offset;
        let mut sorted = edits.to_vec();
        sorted.sort_by_key(|e| (e.range.start.line, e.range.start.character));
        let mut out = text.to_string();
        // 从后往前应用，避免位移
        for e in sorted.iter().rev() {
            let start = offset(&out, e.range.start).expect("start in range");
            let end = offset(&out, e.range.end).expect("end in range");
            out.replace_range(start..end, &e.text);
        }
        out
    }

    #[test]
    fn first_import_lands_inside_php_block_after_namespace() {
        let text = "<?php\nnamespace App;\n/** @Route */\nclass Demo {}\n";
        let file = php_scan::scan(text);
        assert!(file.import_at.is_some(), "应有安全插入点");
        let tag = php_scan::all_doc_tags(&file, text).remove(0);
        let edits = quickfix_edits(text, &file, &tag, "Vendor\\Pkg\\Route");
        assert_eq!(edits.len(), 1, "应生成一条 use 编辑");
        let out = apply_edits(text, &edits);
        assert!(out.starts_with("<?php"), "use 不得跑到 PHP 开放标签之前");
        assert!(out.contains("namespace App;\nuse Vendor\\Pkg\\Route;"), "use 应在 namespace 之后：\n{out}");
        assert!(!out.contains("<?php\nuse"), "use 不得插在 namespace 之前");
    }

    #[test]
    fn first_import_without_namespace_lands_after_open_tag() {
        let text = "<?php\n/** @Route */\nclass Demo {}\n";
        let file = php_scan::scan(text);
        assert!(file.import_at.is_some(), "应有安全插入点");
        let tag = php_scan::all_doc_tags(&file, text).remove(0);
        let edits = quickfix_edits(text, &file, &tag, "Vendor\\Pkg\\Route");
        let out = apply_edits(text, &edits);
        assert!(out.starts_with("<?php\nuse Vendor\\Pkg\\Route;"), "use 应紧跟开放标签：\n{out}");
    }

    #[test]
    fn trait_use_in_class_is_not_an_import_anchor() {
        // 审核用例：类体里的 use SomeTrait 是 trait 组合，不是导入锚点
        let text = "<?php\nnamespace App;\n/** @Route */\nclass Demo {\n    use SomeTrait;\n}\n";
        let file = php_scan::scan(text);
        // trait use 不得进入导入表
        assert!(
            !file.imports.iter().any(|im| im.fqn.contains("SomeTrait")),
            "trait use 不应进导入表"
        );
        let tag = php_scan::all_doc_tags(&file, text).remove(0);
        let edits = quickfix_edits(text, &file, &tag, "Vendor\\Pkg\\Route");
        assert_eq!(edits.len(), 1, "应生成一条 use 编辑");
        let out = apply_edits(text, &edits);
        // use 必须在 namespace 之后、class 之前，绝不能落进类体
        assert!(out.contains("namespace App;\nuse Vendor\\Pkg\\Route;"), "use 应在 namespace 之后：\n{out}");
        assert!(!out.contains("use SomeTrait;\nuse Vendor"), "use 不得插到 trait use 之后（类体内）：\n{out}");
        assert!(out.contains("class Demo {\n    use SomeTrait;\n}"), "类体应保持原样：\n{out}");
    }

    #[test]
    fn first_import_lands_inside_braced_namespace() {
        // 审核 P2：namespace App { } 的 use 必须插在 { 之后（块内）
        let text = "<?php\nnamespace App {\n/** @Route */\nclass Demo {}\n}\n";
        let file = php_scan::scan(text);
        assert!(file.import_at.is_some(), "应有安全插入点");
        let tag = php_scan::all_doc_tags(&file, text).remove(0);
        let edits = quickfix_edits(text, &file, &tag, "Vendor\\Pkg\\Route");
        assert_eq!(edits.len(), 1, "应生成一条 use 编辑");
        let out = apply_edits(text, &edits);
        // use 必须在 { 之后、class 之前
        assert!(out.contains("namespace App {\nuse Vendor\\Pkg\\Route;"), "use 应在花括号块内：\n{out}");
        assert!(!out.contains("<?php\nuse "), "use 不得跑到 namespace 之前：\n{out}");
    }

    #[test]
    fn closure_use_is_not_an_import_anchor() {
        let text = "<?php\nnamespace App;\n$f = function () use ($x) { };\n/** @Route */\nclass Demo {}\n";
        let file = php_scan::scan(text);
        assert!(
            !file.imports.iter().any(|im| im.fqn.contains('x') && im.alias == "x"),
            "闭包捕获不应进导入表"
        );
        let tag = php_scan::all_doc_tags(&file, text).remove(0);
        let edits = quickfix_edits(text, &file, &tag, "Vendor\\Pkg\\Route");
        let out = apply_edits(text, &edits);
        assert!(out.contains("namespace App;\nuse Vendor\\Pkg\\Route;"), "use 应在 namespace 之后：\n{out}");
        assert!(!out.contains("use ($x) { };\nuse Vendor"), "use 不得插到闭包之后：\n{out}");
    }

    #[test]
    fn existing_import_control_appends_after_last_use() {
        let text = "<?php\nnamespace App;\nuse App\\Log\\Logger;\n/** @Route */\nclass Demo {}\n";
        let file = php_scan::scan(text);
        let tag = php_scan::all_doc_tags(&file, text).remove(0);
        let edits = quickfix_edits(text, &file, &tag, "Vendor\\Pkg\\Route");
        assert_eq!(edits.len(), 1);
        let out = apply_edits(text, &edits);
        assert!(out.contains("use App\\Log\\Logger;\nuse Vendor\\Pkg\\Route;"), "应接在已有 use 之后：\n{out}");
    }

    #[test]
    fn no_safe_insertion_point_declines_the_edit() {
        // 没有 PHP 开放标签：不得生成把文本写到文件外的编辑
        let text = "class Demo {}\n";
        let file = php_scan::scan(text);
        assert_eq!(file.import_at, None);
        assert!(import_edit(text, &file, "use Vendor\\Pkg\\Route;").is_none());
    }

    #[test]
    fn needs_import_skips_fully_qualified_and_imported() {
        let text = "<?php\nnamespace App;\nuse Vendor\\Pkg\\Route;\nclass F {}\n";
        let file = php_scan::scan(text);
        assert!(!needs_import(&file, "Route", "Vendor\\Pkg\\Route"));
        assert!(!needs_import(&file, "\\Vendor\\Pkg\\Route", "Vendor\\Pkg\\Route"));
        assert!(needs_import(&file, "Other", "Vendor\\Pkg\\Other"));
        assert!(!needs_import(&file, "F", "App\\F"));
    }
}
