//! 项目注解类索引与导入辅助。
//!
//! 索引「docblock 带 `@Annotation`，或类上标了 `#[Attribute]`」的类，供补全/
//! 跳转/悬停/诊断复用。索引按项目根缓存，TTL 过期或换项目时重建。

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use openidea_plugin::host::Project;
use openidea_plugin::{Range, TextEdit};

use crate::parse::php_scan;
use crate::support::text::{byte_range, insert_edit};

/// 每个 glob 最多扫描多少 PHP 文件（provider 有 50ms 预算）。
pub const MAX_INDEX_FILES: u32 = 3000;
/// 注解类几乎都在 `Annotation/` 目录或文件名含 `Annotation` / `Attribute`。
pub const INDEX_GLOBS: [&str; 4] = [
    "**/Annotation/*.php",
    "**/Annotation/**/*.php",
    "**/*Annotation*.php",
    "**/*Attribute*.php",
];
/// 索引多久过期。
pub const INDEX_TTL: Duration = Duration::from_secs(60);

/// 项目里的一个注解类。
pub struct AnnotationClass {
    pub fqn: String,
    pub short: String,
    pub path: String,
    pub range: Range,
    pub doc: String,
}

/// 项目注解类索引。
#[derive(Default)]
pub struct AnnotationIndex {
    pub root: String,
    pub items: Vec<AnnotationClass>,
    by_short: BTreeMap<String, Vec<usize>>,
    by_fqn: BTreeMap<String, usize>,
    pub files: usize,
    pub built: Option<Instant>,
}

impl AnnotationIndex {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 先按全限定名找，找不到再按唯一短名兜底。
    pub fn find(&self, fqn: &str) -> Option<&AnnotationClass> {
        if let Some(at) = self.by_fqn.get(&fqn.to_ascii_lowercase()) {
            return Some(&self.items[*at]);
        }
        match self.by_short.get(&php_scan::short_name(fqn).to_ascii_lowercase())?.as_slice() {
            [only] => Some(&self.items[*only]),
            _ => None,
        }
    }

    pub(crate) fn insert(&mut self, class: AnnotationClass, fqn: String) {
        let at = self.items.len();
        self.by_short.entry(class.short.to_ascii_lowercase()).or_default().push(at);
        self.by_fqn.entry(fqn.to_ascii_lowercase()).or_insert(at);
        self.items.push(class);
    }
}

/// 建项目注解类索引。
pub fn build(project: &Project) -> AnnotationIndex {
    let mut index = AnnotationIndex {
        root: project.root().unwrap_or_default(),
        built: Some(Instant::now()),
        ..AnnotationIndex::default()
    };
    let mut seen = BTreeSet::new();
    for glob in INDEX_GLOBS {
        let Ok(paths) = project.find_files(glob, MAX_INDEX_FILES) else { continue };
        for path in paths {
            if !seen.insert(path.clone()) || path.contains("/node_modules/") {
                continue;
            }
            let Ok(text) = project.read_file(&path) else { continue };
            index.files += 1;
            let file = php_scan::scan(&text);
            for class in file.classes.iter().filter(|class| class.is_annotation) {
                let fqn = match file.namespace.as_deref() {
                    Some(ns) if !ns.is_empty() => format!("{ns}\\{}", class.name),
                    _ => class.name.clone(),
                };
                let fqn_lower = fqn.clone();
                index.insert(
                    AnnotationClass {
                        fqn,
                        short: class.name.clone(),
                        path: path.clone(),
                        range: byte_range(&text, class.name_at, class.name_at + class.name.len()),
                        doc: class.doc.clone(),
                    },
                    fqn_lower,
                );
            }
        }
    }
    index
}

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
