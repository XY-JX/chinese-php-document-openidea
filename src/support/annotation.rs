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

    fn insert(&mut self, class: AnnotationClass, fqn: String) {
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

/// 一条 `use` 文本编辑，插在已有导入之后。
pub fn import_edit(text: &str, file: &php_scan::PhpScan, statement: &str) -> TextEdit {
    insert_edit(text, file.import_at, &format!("\n{statement}"))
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
    if needs_import(file, &annotation.name, fqn)
        && let Some(statement) = plan.statement {
            edits.push(import_edit(text, file, &statement));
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
