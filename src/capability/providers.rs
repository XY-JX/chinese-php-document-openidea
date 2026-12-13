//! 注解相关 provider：补全、跳转定义、代码动作、诊断。

use openidea_plugin::diagnostics::DiagnosticsProvider;
use openidea_plugin::providers::{CodeAction, CompletionItem, CompletionKind, Document, Providers};
use openidea_plugin::{Diagnostic, Location, Severity, host, text};

use crate::support::annotation::{self};
use crate::app::ChinesePhpDocument;
use crate::parse::php_scan;
use crate::support::text::{byte_range, touches};

impl ChinesePhpDocument {
    /// 注解索引过期或换了项目就重建。新鲜且同项目时跳过宿主调用。
    pub(crate) fn ensure_annotation_index(&self, path: &str) {
        {
            let idx = self.annotations.borrow();
            let fresh = idx.built.is_some_and(|at| at.elapsed() <= annotation::INDEX_TTL);
            if fresh && (idx.root.is_empty() || path.starts_with(&idx.root)) {
                return;
            }
        }
        let Some(project) = host::project_of(path) else { return };
        let root = project.root().unwrap_or_default();
        let mut idx = self.annotations.borrow_mut();
        let stale = idx.built.is_none_or(|at| at.elapsed() > annotation::INDEX_TTL);
        if stale || idx.root != root {
            *idx = annotation::build(&project);
        }
    }

    /// 注解类定义位置：先查索引，再按 PSR-4 / vendor 布局兜底。
    pub(crate) fn annotation_class_location(&self, project: Option<&openidea_plugin::host::Project>, fqn: &str) -> Option<Location> {
        if let Some(class) = self.annotations.borrow().find(fqn) {
            return Some(Location { path: class.path.clone(), range: class.range });
        }
        let (path, text) = self.read_class_file(project, fqn)?;
        let short = php_scan::short_name(fqn).to_string();
        let at = php_scan::class_at(&text, &short)?;
        Some(Location { path, range: byte_range(&text, at, at + short.len()) })
    }

    /// 读出类所在文件：索引命中路径 → `app/` `src/` 根 → vendor 布局。
    pub(crate) fn read_class_file(&self, project: Option<&openidea_plugin::host::Project>, fqn: &str) -> Option<(String, String)> {
        
        let project = project?;
        if let Some(class) = self.annotations.borrow().find(fqn) {
            let path = class.path.clone();
            if let Ok(text) = project.read_file(&path) {
                return Some((path, text));
            }
        }
        let root = project.root().unwrap_or_default();
        let rel = fqn.trim_start_matches('\\').replace('\\', "/");
        for prefix in ["app/", "src/", ""] {
            let path = format!("{root}/{prefix}{rel}.php");
            if let Ok(text) = project.read_file(&path) {
                return Some((path, text));
            }
        }
        let mut segs = rel.split('/');
        if let (Some(vendor), Some(pkg)) = (segs.next(), segs.next()) {
            let rest = segs.collect::<Vec<_>>().join("/");
            if !rest.is_empty() {
                let base = format!("{root}/vendor/{}/{}", vendor.to_ascii_lowercase(), pkg.to_ascii_lowercase());
                for path in [format!("{base}/src/{rest}.php"), format!("{base}/{rest}.php")] {
                    if let Ok(text) = project.read_file(&path) {
                        return Some((path, text));
                    }
                }
            }
        }
        None
    }

    /// 注解参数值指向的定义：`callback="exec"` → 方法，`Foo::class` → 类。
    pub(crate) fn annotation_arg_target(&self, doc: &Document, file: &php_scan::PhpScan, arg: &php_scan::DocArg) -> Option<Location> {
        let value = arg.value.trim();
        if value.is_empty() { return None; }
        let project = host::project_of(&doc.path);
        if value.starts_with('{') {
            let inner = value.trim_start_matches('{').trim_end_matches('}');
            let mut target_class: Option<String> = None;
            let mut method: Option<String> = None;
            for part in inner.split(',') {
                let part = part.trim();
                if part.is_empty() { continue; }
                if let Some(head) = part.strip_suffix("::class") {
                    target_class = Some(head.trim().to_string());
                } else if let Some(name) = php_scan::unquote(part) {
                    method = Some(name);
                } else if !part.contains("::") {
                    method = Some(part.to_string());
                }
            }
            if let Some(class_name) = target_class {
                let fqn = php_scan::resolve(&class_name, file)?;
                if let Some(name) = method.as_deref()
                    && let Some(loc) = self.method_location(project.as_ref(), &fqn, name) {
                        return Some(loc);
                    }
                return self.annotation_class_location(project.as_ref(), &fqn);
            }
            return self.method_in_document(doc, file, method.as_deref()?);
        }
        if let Some(head) = value.strip_suffix("::class") {
            let fqn = php_scan::resolve(head.trim(), file)?;
            return self.annotation_class_location(project.as_ref(), &fqn);
        }
        if value.contains('\\') {
            let fqn = php_scan::resolve(value, file)?;
            if let Some(loc) = self.annotation_class_location(project.as_ref(), &fqn) {
                return Some(loc);
            }
        }
        let name = php_scan::unquote(value).unwrap_or_else(|| value.to_string());
        if let Some(loc) = self.method_in_document(doc, file, &name) {
            return Some(loc);
        }
        let fqn = php_scan::resolve(&name, file)?;
        self.annotation_class_location(project.as_ref(), &fqn)
    }

    /// 当前文件里的方法定义；找不到再试父类。复用已扫描结果。
    pub(crate) fn method_in_document(&self, doc: &Document, file: &php_scan::PhpScan, name: &str) -> Option<Location> {
        if let Some(at) = php_scan::function_at(&doc.text, name) {
            return Some(Location { path: doc.path.clone(), range: byte_range(&doc.text, at, at + name.len()) });
        }
        let parent = file.extends.as_deref()?;
        let fqn = php_scan::resolve(parent, file)?;
        let project = host::project_of(&doc.path)?;
        self.method_location(Some(&project), &fqn, name)
    }

    /// 指定类里的方法定义。
    pub(crate) fn method_location(&self, project: Option<&openidea_plugin::host::Project>, fqn: &str, name: &str) -> Option<Location> {
        let (path, text) = self.read_class_file(project, fqn)?;
        let at = php_scan::function_at(&text, name)?;
        Some(Location { path, range: byte_range(&text, at, at + name.len()) })
    }
}

impl Providers for ChinesePhpDocument {
    fn completion(&mut self, doc: &Document, at: openidea_plugin::Position, _trigger: Option<&str>) -> Vec<CompletionItem> {
        if doc.language != "php" { return Vec::new(); }
        let Some(cursor) = text::offset(&doc.text, at) else { return Vec::new() };
        let file = self.cached_scan(doc);
        let Some((_insert_at, typed)) = php_scan::tag_prefix(&file, &doc.text, cursor) else {
            // 代码区：内置函数 + 项目符号补全（中文说明）
            let mut items = builtin_completions(&doc.text, cursor);
            items.extend(symbol_completions(&doc.path, &doc.text, cursor));
            return items;
        };
        self.ensure_annotation_index(&doc.path);
        let idx = self.annotations.borrow();
        if idx.is_empty() { return Vec::new(); }
        let mut items = Vec::new();
        for class in &idx.items {
            if !php_scan::name_matches(&class.short, &class.fqn, &typed, &file) {
                continue;
            }
            let mut item = CompletionItem::new(&class.short, CompletionKind::Class);
            item.detail = Some(class.fqn.clone());
            item.insert_text = class.short.clone();
            item.filter_text = Some(class.short.clone());
            item.sort_text = Some(format!("{}{}", if typed.eq_ignore_ascii_case(&class.short) { 0 } else { 1 }, class.short));
            if !class.doc.is_empty() {
                item.documentation = Some(class.doc.clone());
            }
            if typed.starts_with('\\') {
                item.insert_text = format!("\\{}", class.fqn);
            } else {
                let plan = php_scan::plan_import(&file, &class.fqn);
                item.insert_text = plan.insert_text;
                if annotation::needs_import(&file, &typed, &class.fqn) {
                    // 无安全插入点时退化为全限定名插入，绝不把 use 写到 PHP 块外。
                    match plan.statement.and_then(|s| annotation::import_edit(&doc.text, &file, &s)) {
                        Some(edit) => item.additional_edits.push(edit),
                        None => item.insert_text = format!("\\{}", class.fqn),
                    }
                }
            }
            items.push(item);
            if items.len() >= 200 {
                break;
            }
        }
        items
    }

    fn definition(&mut self, doc: &Document, at: openidea_plugin::Position) -> Vec<Location> {
        if doc.language != "php" { return Vec::new(); }
        let Some(cursor) = text::offset(&doc.text, at) else { return Vec::new() };
        let file = self.cached_scan(doc);
        let Some((annotation_tag, arg)) = php_scan::tag_and_arg_at(&file, &doc.text, cursor) else { return Vec::new() };
        self.ensure_annotation_index(&doc.path);
        if let Some(arg) = arg {
            return match self.annotation_arg_target(doc, &file, &arg) {
                Some(location) => vec![location],
                None => Vec::new(),
            };
        }
        let Some(fqn) = php_scan::resolve(&annotation_tag.name, &file) else { return Vec::new() };
        let project = host::project_of(&doc.path);
        match self.annotation_class_location(project.as_ref(), &fqn) {
            Some(location) => vec![location],
            None => Vec::new(),
        }
    }

    fn code_actions(&mut self, doc: &Document, selection: openidea_plugin::Range) -> Vec<CodeAction> {
        if doc.language != "php" { return Vec::new(); }
        let file = self.cached_scan(doc);
        self.ensure_annotation_index(&doc.path);
        let idx = self.annotations.borrow();
        if idx.is_empty() { return Vec::new(); }
        let mut actions = Vec::new();
        for tag in php_scan::all_doc_tags(&file, &doc.text) {
            let inner = byte_range(&doc.text, tag.start, tag.end);
            if !touches(selection, inner) {
                continue;
            }
            let Some(fqn) = php_scan::resolve(&tag.name, &file) else { continue };
            let Some(class) = idx.find(&fqn) else { continue };
            if fqn.eq_ignore_ascii_case(&class.fqn) {
                continue;
            }
            let class_fqn = class.fqn.clone();
            let edits = annotation::quickfix_edits(&doc.text, &file, &tag, &class_fqn);
            if edits.is_empty() {
                continue;
            }
            actions.push(CodeAction {
                title: format!("Import annotation '{class_fqn}'"),
                kind: Some("quickfix".to_string()),
                preferred: true,
                edits: vec![(doc.path.clone(), edits)],
                data: None,
            });
        }
        actions
    }
}

impl DiagnosticsProvider for ChinesePhpDocument {
    fn diagnostics(&mut self, doc: &Document) -> Vec<Diagnostic> {
        if doc.language != "php" { return Vec::new(); }
        let file = self.cached_scan(doc);
        let mut out = Vec::new();
        // 弃用/移除函数警告（与注解无关，总在跑）
        out.extend(deprecated_diagnostics(doc));
        self.ensure_annotation_index(&doc.path);
        // 项目里一个注解类都没有，说明不用注解，别刷注解警告。
        if self.annotations.borrow().is_empty() {
            return out;
        }
        for tag in php_scan::all_doc_tags(&file, &doc.text) {
            let Some(fqn) = php_scan::resolve(&tag.name, &file) else { continue };
            if self.annotations.borrow().find(&fqn).is_some() {
                continue;
            }
            let project = host::project_of(&doc.path);
            if self.annotation_class_location(project.as_ref(), &fqn).is_some() {
                continue;
            }
            out.push(
                Diagnostic::new(
                    byte_range(&doc.text, tag.start, tag.end),
                    Severity::Warning,
                    format!("无法解析注解 `{}`", tag.name),
                )
                .code("unknown-annotation"),
            );
        }
        out
    }
}

/// PHP 内置函数补全：按已输入前缀匹配内置名，给出中文一句话说明。
fn builtin_completions(text: &str, cursor: usize) -> Vec<CompletionItem> {
    let b = text.as_bytes();
    let mut start = cursor.min(b.len());
    while start > 0 && (b[start - 1].is_ascii_alphanumeric() || b[start - 1] == b'_') {
        start -= 1;
    }
    let typed = &text[start..cursor.min(b.len())];
    if typed.is_empty() { return Vec::new(); }
    let lower = typed.to_ascii_lowercase();
    let mut items = Vec::new();
    for name in crate::content::docs::BUILTIN_NAMES.iter() {
        if !name.starts_with(&lower) { continue; }
        let doc = crate::content::docs::document_for(name).or_else(|| crate::content::docs::original_for(name));
        let summary = doc.and_then(first_line_summary);
        let mut item = CompletionItem::new(name, CompletionKind::Function);
        item.detail = Some(format!("{name}()"));
        if let Some(s) = summary {
            item.documentation = Some(s);
        }
        item.sort_text = Some(format!("{}{}", if *name == lower { 0 } else { 1 }, name));
        items.push(item);
        if items.len() >= 100 { break; }
    }
    items
}

/// 文档 Markdown 的一句话摘要（首个非签名的正文行）。
fn first_line_summary(markdown: &str) -> Option<String> {
    let mut in_fence = false;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("\u{60}\u{60}\u{60}") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() || trimmed == "---" { continue; }
        let clean = trimmed.trim_start_matches('*').trim();
        if clean.is_empty() || clean.starts_with('[') { continue; }
        return Some(clean.to_string());
    }
    None
}

/// 扫描调用点，对弃用/移除的 PHP 内置函数给出中文警告。
fn deprecated_diagnostics(doc: &Document) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    // 只扫代码区，跳过字符串/注释/heredoc，避免误报
    crate::support::text::for_each_call_paren(&doc.text, |paren| {
        let b = doc.text.as_bytes();
        let mut name_end = paren;
        while name_end > 0 && (b[name_end - 1].is_ascii_alphanumeric() || b[name_end - 1] == b'_') {
            name_end -= 1;
        }
        if name_end < paren {
            let name = &doc.text[name_end..paren];
            if let Some(info) = crate::content::deprecated::deprecated_function(name) {
                out.push(
                    Diagnostic::new(
                        byte_range(&doc.text, name_end, paren),
                        Severity::Warning,
                        format!("{} \u{60}{}\u{60}：{}", info.since, name, info.replacement),
                    )
                    .code("deprecated-function"),
                );
            }
        }
        true
    });
    out
}


/// 项目符号补全：查当前文档类声明与项目符号索引，给出 docblock 摘要。
fn symbol_completions(doc_path: &str, text: &str, cursor: usize) -> Vec<CompletionItem> {
    use openidea_plugin::host;
    let b = text.as_bytes();
    let mut start = cursor.min(b.len());
    while start > 0 && (b[start - 1].is_ascii_alphanumeric() || b[start - 1] == b'_') {
        start -= 1;
    }
    let typed = &text[start..cursor.min(b.len())];
    if typed.is_empty() { return Vec::new(); }
    let lower = typed.to_ascii_lowercase();
    let mut items = Vec::new();
    let mut seen = std::collections::BTreeSet::new();

    // 1. 当前文档里的类/接口/trait/enum 声明（含 docblock 摘要）
    let file = crate::parse::php_scan::scan(text);
    for class in &file.classes {
        if !class.name.to_ascii_lowercase().starts_with(&lower) { continue; }
        if !seen.insert(class.name.clone()) { continue; }
        let mut item = CompletionItem::new(&class.name, CompletionKind::Class);
        item.detail = Some(class.name.clone());
        if !class.doc.is_empty() { item.documentation = Some(class.doc.clone()); }
        item.sort_text = Some(format!("0{}", class.name));
        items.push(item);
    }
    // 2. 项目符号索引（跨文件）
    if let Ok(projects) = host::projects()
        && let Some(project) = crate::content::source::locate_project(&projects, doc_path)
            && let Ok(symbols) = project.symbols(typed, 16) {
                for s in &symbols {
                    if !s.name.to_ascii_lowercase().starts_with(&lower) { continue; }
                    if !seen.insert(s.name.clone()) { continue; }
                    let is_class = matches!(s.kind.as_str(), "class" | "interface" | "trait" | "enum");
                    let mut item = CompletionItem::new(&s.name, if is_class { CompletionKind::Class } else { CompletionKind::Function });
                    item.detail = Some(s.container.clone().unwrap_or_else(|| s.kind.clone()));
                    item.sort_text = Some(format!("1{}", s.name));
                    items.push(item);
                    if items.len() >= 100 { break; }
                }
            }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_builtin_completion_prefix_match() {
        let items = builtin_completions("<?php\nstrp", 12);
        let names: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert!(names.iter().any(|n| n.starts_with("strp")), "{names:?}");
        // 应有中文说明
        assert!(items.iter().any(|i| i.documentation.is_some()), "应给中文摘要");
    }

    #[test]
    fn edge_builtin_completion_no_prefix_is_empty() {
        // 前缀为空时不弹补全（避免刷屏）
        assert!(builtin_completions("<?php\n(", 7).is_empty());
    }

    #[test]
    fn edge_builtin_completion_case_insensitive() {
        let items = builtin_completions("<?php\nSTRP", 11);
        assert!(items.iter().any(|i| i.label.starts_with("strp") || i.label.starts_with("STRP")), "{:?}", items.iter().map(|i| &i.label).collect::<Vec<_>>());
    }

    #[test]
    fn edge_deprecated_skips_strings_and_comments() {
        // 字符串/注释里的调用不得误报
        let doc = Document { language: "php".into(), text: "<?php\n// each($x);\n$a = \"mysql_query($sql)\";\n/* ereg($p) */\nstrlen($s);\n".into(), ..Document::default() };
        let diags = deprecated_diagnostics(&doc);
        assert!(diags.is_empty(), "字符串/注释内不应误报：{:?}", diags.iter().map(|d| &d.message).collect::<Vec<_>>());
    }

    #[test]
    fn edge_deprecated_still_finds_real_calls() {
        let doc = Document { language: "php".into(), text: "<?php\n$x = each($arr);\n".into(), ..Document::default() };
        let diags = deprecated_diagnostics(&doc);
        assert_eq!(diags.len(), 1);
    }

    #[test]
    fn edge_symbol_completion_includes_local_class() {
        let _mock = openidea_plugin::mock::MockHost::install();
        let text = "<?php\n/** 订单服务 */\nclass OrderService {}\nOrd";
        let items = symbol_completions("", text, text.len());
        let names: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert!(names.contains(&"OrderService"), "{names:?}");
        // 应带 docblock 摘要
        let it = items.iter().find(|i| i.label == "OrderService").unwrap();
        assert!(it.documentation.as_deref().unwrap_or("").contains("订单服务"), "{:?}", it.documentation);
    }

    #[test]
    fn edge_symbol_completion_no_prefix_empty() {
        let _mock = openidea_plugin::mock::MockHost::install();
        assert!(symbol_completions("", "<?php\n(", 7).is_empty());
    }

    #[test]
    fn edge_deprecated_diagnostics_finds_calls() {
        let doc = Document { language: "php".into(), text: "<?php\n$x = each($arr);\nmysql_query($sql);\nstrlen($s);\n".into(), ..Document::default() };
        let diags = deprecated_diagnostics(&doc);
        assert_eq!(diags.len(), 2, "{:?}", diags.iter().map(|d| &d.message).collect::<Vec<_>>());
        assert!(diags.iter().any(|d| d.message.contains("each")));
        assert!(diags.iter().any(|d| d.message.contains("mysql_query")));
        // strlen 不是弃用
        assert!(!diags.iter().any(|d| d.message.contains("strlen")));
    }

    #[test]
    fn edge_deprecated_review_fixture_warns_only_real_call() {
        // 审核 P2 夹具：注释与字符串里的调用不报，只报最后一行真实调用
        let doc = Document {
            language: "php".into(),
            text: "<?php\n// each($items);\n$example = 'mysql_query($sql)';\neach($items);\n".into(),
            ..Document::default()
        };
        let diags = deprecated_diagnostics(&doc);
        assert_eq!(
            diags.len(),
            1,
            "应只有 1 条真实调用警告：{:?}",
            diags.iter().map(|d| &d.message).collect::<Vec<_>>()
        );
    }

    /// 把返回的编辑套回源码（与 annotation 测试同法：从后往前应用）。
    fn apply_edits(text: &str, edits: &[openidea_plugin::TextEdit]) -> String {
        use openidea_plugin::text::offset;
        let mut sorted = edits.to_vec();
        sorted.sort_by_key(|e| (e.range.start.line, e.range.start.character));
        let mut out = text.to_string();
        for e in sorted.iter().rev() {
            let start = offset(&out, e.range.start).expect("start in range");
            let end = offset(&out, e.range.end).expect("end in range");
            out.replace_range(start..end, &e.text);
        }
        out
    }

    #[test]
    fn same_length_edit_quickfix_uses_fresh_scan() {
        // 审核 P2 复现：同字节数改写后（文档版本 +1）再次请求导入，
        // 不得复用旧扫描锚点，use 必须落在各自文本的正确位置。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        let mut idx = annotation::AnnotationIndex::default();
        idx.insert(
            annotation::AnnotationClass {
                fqn: "Vendor\\Pkg\\Route".into(),
                short: "Route".into(),
                path: "Route.php".into(),
                range: byte_range("Route", 0, 5),
                doc: String::new(),
            },
            "vendor\\pkg\\route".into(),
        );
        app.annotations = std::cell::RefCell::new(idx);
        // 同长度：花括号形态靠去掉尾部 3 字节填充补偿
        let text1 = "<?php\nnamespace App;\n/** @Route */\nclass Demo {}\n//\n";
        let text2 = "<?php\nnamespace App {\n/** @Route */\nclass Demo {}\n}\n";
        assert_eq!(text1.len(), text2.len(), "复现条件：两次文本字节数相同");
        let doc1 = Document { path: "x.php".into(), language: "php".into(), version: 1, text: text1.into() };
        let doc2 = Document { path: "x.php".into(), language: "php".into(), version: 2, text: text2.into() };
        let a1 = app.code_actions(&doc1, byte_range(text1, 0, text1.len()));
        let a2 = app.code_actions(&doc2, byte_range(text2, 0, text2.len()));
        assert_eq!(a1.len(), 1, "v1 应有一条导入修复");
        assert_eq!(a2.len(), 1, "v2 应有一条导入修复");
        let out1 = apply_edits(text1, &a1[0].edits[0].1);
        let out2 = apply_edits(text2, &a2[0].edits[0].1);
        assert!(out1.contains("namespace App;\nuse Vendor\\Pkg\\Route;"), "v1：use 应在 namespace 之后：\n{out1}");
        assert!(out2.contains("namespace App {\nuse Vendor\\Pkg\\Route;"), "v2：use 应在花括号块内：\n{out2}");
        assert!(!out2.contains("namespace App \nuse"), "v2：use 不得插在 namespace 与左花括号之间：\n{out2}");
    }
}

