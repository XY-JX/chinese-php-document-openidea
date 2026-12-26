//! 注解相关 provider：补全、跳转定义、代码动作、诊断。

use openidea_plugin::diagnostics::DiagnosticsProvider;
use openidea_plugin::providers::{CodeAction, CompletionItem, CompletionKind, Document, Providers};
use openidea_plugin::{Diagnostic, Location, Severity, TextEdit, text};

use crate::support::annotation::{self};
use crate::app::ChinesePhpDocument;
use crate::parse::php_scan;
use crate::support::text::{byte_range, touches};

impl ChinesePhpDocument {
    /// 注解类定义位置：索引期类注册直接给出路径与名范围，零远程。
    /// `short_fallback`：非限定引用才允许唯一短名兜底（见 `app::short_fallback_allowed`）。
    pub(crate) fn annotation_class_location(&self, doc_path: &str, fqn: &str, short_fallback: bool) -> Option<Location> {
        let short = php_scan::short_name(fqn);
        let info = self.class_info_cached(doc_path, short, Some(fqn), short_fallback)?;
        Some(Location { path: info.path.clone(), range: info.range })
    }

    /// 注解参数值指向的定义：`callback="exec"` → 方法，`Foo::class` → 类。
    pub(crate) fn annotation_arg_target(&self, doc: &Document, file: &php_scan::PhpScan, arg: &php_scan::DocArg) -> Option<Location> {
        let value = arg.value.trim();
        if value.is_empty() { return None; }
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
                let fallback = crate::app::short_fallback_allowed(&class_name, file);
                if let Some(name) = method.as_deref()
                    && let Some(loc) = self.method_location(&doc.path, &fqn, name, fallback) {
                        return Some(loc);
                    }
                return self.annotation_class_location(&doc.path, &fqn, fallback);
            }
            return self.method_in_document(doc, file, method.as_deref()?);
        }
        if let Some(head) = value.strip_suffix("::class") {
            let fqn = php_scan::resolve(head.trim(), file)?;
            return self.annotation_class_location(&doc.path, &fqn, crate::app::short_fallback_allowed(head.trim(), file));
        }
        if value.contains('\\') {
            let fqn = php_scan::resolve(value, file)?;
            if let Some(loc) = self.annotation_class_location(&doc.path, &fqn, crate::app::short_fallback_allowed(value, file)) {
                return Some(loc);
            }
        }
        let name = php_scan::unquote(value).unwrap_or_else(|| value.to_string());
        if let Some(loc) = self.method_in_document(doc, file, &name) {
            return Some(loc);
        }
        let fqn = php_scan::resolve(&name, file)?;
        self.annotation_class_location(&doc.path, &fqn, crate::app::short_fallback_allowed(&name, file))
    }

    /// 当前文件里的方法定义；找不到再试父类。复用已扫描结果。
    pub(crate) fn method_in_document(&self, doc: &Document, file: &php_scan::PhpScan, name: &str) -> Option<Location> {
        if let Some(at) = php_scan::function_at(&doc.text, name) {
            return Some(Location { path: doc.path.clone(), range: byte_range(&doc.text, at, at + name.len()) });
        }
        let parent = file.extends.as_deref()?;
        let fqn = php_scan::resolve(parent, file)?;
        self.method_location(&doc.path, &fqn, name, crate::app::short_fallback_allowed(parent, file))
    }

    /// 指定类里的方法定义：索引期事实表按 (类, 方法名) 命中，零远程。
    pub(crate) fn method_location(&self, _doc_path: &str, fqn: &str, name: &str, _short_fallback: bool) -> Option<Location> {
        let facts = self.facts.borrow();
        for fact in facts.defs_of(name) {
            let hit = fact.container.as_deref().is_some_and(|c| {
                let short = php_scan::short_name(c);
                short.eq_ignore_ascii_case(fqn) || c.eq_ignore_ascii_case(fqn)
            });
            if hit {
                return Some(Location { path: fact.path.clone(), range: fact.range });
            }
        }
        None
    }

    /// `@` 注解补全候选：项目符号索引按前缀查类 + 当前文档已有注解引用，
    /// 逐个按需解析（FQN/docblock 摘要/注解标记）；见过的注解排序加成。
    fn annotation_completions(&self, doc: &Document, file: &php_scan::PhpScan, typed: &str) -> Vec<CompletionItem> {
        use crate::app::ClassInfo;
        use std::collections::BTreeMap;
        // 小写 FQN → 类；同名类各自成项，靠 detail=FQN 区分。
        let mut by_fqn: BTreeMap<String, ClassInfo> = BTreeMap::new();
        // 1) 索引期类注册：用 typed 的短名尾巴查（`Vendor\Pkg\Rou` → `Rou`），
        //    再按真实 FQN/短名前缀过滤——限定名输入与 FQN 前缀匹配等价。
        if !typed.is_empty() {
            let tail = php_scan::short_name(typed.trim_start_matches('\\'));
            for info in self.facts.borrow().classes_by_prefix(tail, 32) {
                let short = php_scan::short_name(&info.fqn).to_string();
                if !info.is_annotation { continue; }
                if !php_scan::name_matches(&short, &info.fqn, typed, file) { continue; }
                by_fqn.insert(info.fqn.to_ascii_lowercase(), info);
            }
        }
        // 2) 当前文档已有注解引用（补「再写一个同类注解」的场景，含空前缀）
        for tag in php_scan::all_doc_tags(file, &doc.text) {
            let short = php_scan::short_name(tag.name.trim_start_matches('\\')).to_string();
            if !php_scan::name_matches(&short, &tag.name, typed, file) { continue; }
            let fallback = crate::app::short_fallback_allowed(&tag.name, file);
            if let Some(fqn) = php_scan::resolve(&tag.name, file)
                && let Some(info) = self.class_info_cached(&doc.path, &short, Some(&fqn), fallback)
                    && info.is_annotation {
                        by_fqn.insert(info.fqn.to_ascii_lowercase(), info);
                    }
        }
        let seen = self.seen_annotations.borrow();
        let mut items = Vec::new();
        for (key, info) in &by_fqn {
            let short = php_scan::short_name(&info.fqn).to_string();
            let mut item = CompletionItem::new(&short, CompletionKind::Class);
            item.detail = Some(info.fqn.clone());
            item.insert_text = short.clone();
            item.filter_text = Some(short.clone());
            item.sort_text = Some(format!(
                "{}{}{}",
                if seen.contains(key) { 0 } else { 1 },
                if typed.eq_ignore_ascii_case(&short) { 0 } else { 1 },
                short
            ));
            if !info.doc.is_empty() {
                item.documentation = Some(info.doc.clone());
            }
            if typed.starts_with('\\') {
                item.insert_text = format!("\\{}", info.fqn);
            } else {
                let plan = php_scan::plan_import(file, &info.fqn);
                item.insert_text = plan.insert_text;
                if annotation::needs_import(file, typed, &info.fqn) {
                    // 无安全插入点时退化为全限定名插入，绝不把 use 写到 PHP 块外。
                    match plan.statement.and_then(|s| annotation::import_edit(&doc.text, file, &s)) {
                        Some(edit) => item.additional_edits.push(edit),
                        None => item.insert_text = format!("\\{}", info.fqn),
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
    /// 用户代码弃用调用：项目符号带 `@deprecated` docblock 或 `#[\Deprecated]` 属性时警告。
    /// 有接收者的方法调用须解析出类名才报；裸调用只认函数，避免同名误报。
    pub(crate) fn userland_deprecated_diagnostics(&self, doc: &Document) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        let ix = crate::support::text::LineIndex::new(&doc.text);
        crate::support::text::for_each_call_paren(&doc.text, |paren| {
            let Some((name_end, name)) = callee_name(&doc.text, paren) else { return true };
            // 内置弃用表已报过；关键字/语言结构不查项目符号
            if crate::content::deprecated::deprecated_function(name).is_some() {
                return true;
            }
            let lower = name.to_ascii_lowercase();
            if crate::app::PHP_KEYWORDS.contains(&lower.as_str()) {
                return true;
            }
            let receiver = crate::parse::receiver::receiver_before(&doc.text, name_end);
            let preferred = receiver
                .as_ref()
                .and_then(|it| crate::parse::receiver::resolve_class(&doc.text, name_end, it));
            // 解析不出接收者类时宁可漏报不误报
            if receiver.is_some() && preferred.is_none() {
                return true;
            }
            if let Some(message) = self.userland_deprecated(&doc.path, name, preferred.as_deref()) {
                let label = match preferred.as_deref() {
                    Some(class) => format!("{class}::{name}()"),
                    None => format!("{name}()"),
                };
                let text = if message.is_empty() {
                    format!("已弃用 \u{60}{label}\u{60}")
                } else {
                    format!("已弃用 \u{60}{label}\u{60}：{message}")
                };
                out.push(
                    Diagnostic::new(ix.range(&doc.text, name_end, name_end + name.len()), Severity::Warning, text)
                        .code("deprecated-function"),
                );
            }
            true
        });
        out
    }
    /// 弃用函数的 1:1 改名 quickfix（`mbereg(` → `mb_ereg(` 等）：只改名字，
    /// 调用形态不动；参数形态有变的弃用项不提供一键改名。
    /// 只有**确认是全局内置**才给编辑（审核 P2×3）：语法形态 + 非导入别名 +
    /// 项目无同名定义。
    pub(crate) fn deprecated_rename_actions(
        &self,
        doc: &Document,
        file: &crate::parse::php_scan::PhpScan,
        selection: openidea_plugin::Range,
    ) -> Vec<CodeAction> {
        let mut out = Vec::new();
        let ix = crate::support::text::LineIndex::new(&doc.text);
        crate::support::text::for_each_call_paren(&doc.text, |paren| {
            if let Some((name_end, name)) = callee_name(&doc.text, paren)
                && let Some((_, replacement)) = crate::content::deprecated::rename_target(name)
                && is_global_call(&doc.text, name_end)
                // 导入别名（`use function X\y as mbereg`）与项目同名定义都说明
                // 调用的不是全局内置。
                && !file.imports.iter().any(|im| im.alias.eq_ignore_ascii_case(name))
                && !file.fn_imports.iter().any(|im| im.alias.eq_ignore_ascii_case(name))
                && self.definition_cached(&doc.path, name, None).is_none()
            {
                let inner = ix.range(&doc.text, name_end, name_end + name.len());
                if touches(selection, inner) {
                    out.push(CodeAction {
                        title: format!("改用 \u{60}{replacement}()\u{60}"),
                        kind: Some("quickfix".to_string()),
                        preferred: true,
                        edits: vec![(doc.path.clone(), vec![TextEdit { range: inner, text: replacement.to_string() }])],
                        data: None,
                    });
                }
            }
            true
        });
        out
    }
}

impl Providers for ChinesePhpDocument {
    fn completion(&mut self, doc: &Document, at: openidea_plugin::Position, _trigger: Option<&str>) -> Vec<CompletionItem> {
        self.completion_list(doc, at, _trigger).items
    }

    /// 动态补全（API 1.16，`incomplete: true`）：项目符号按前缀查询且结果被截断时，
    /// 标 incomplete——用户继续输入时宿主带新文本再问一次（更窄前缀、更准结果），
    /// 而不是在本地过滤首轮可能不全的列表。内置函数表是有限集，恒完整。
    fn completion_list(&mut self, doc: &Document, at: openidea_plugin::Position, _trigger: Option<&str>) -> openidea_plugin::providers::CompletionList {
        if doc.language != "php" {
            return openidea_plugin::providers::CompletionList { items: Vec::new(), incomplete: false };
        }
        let Some(cursor) = text::offset(&doc.text, at) else {
            return openidea_plugin::providers::CompletionList { items: Vec::new(), incomplete: false };
        };
        let file = self.cached_scan(doc);
        let Some((_insert_at, typed)) = php_scan::tag_prefix(&file, &doc.text, cursor) else {
            // 代码区：内置函数 + 项目符号补全（中文说明）。`file` 是上面
            // cached_scan 的共享结果——补全逐键触发，不得再全文件重扫。
            let mut items = builtin_completions(&doc.text, cursor);
            let (symbols, truncated) = symbol_completions(self, &file, &doc.text, cursor);
            items.extend(symbols);
            return openidea_plugin::providers::CompletionList { items, incomplete: truncated };
        };
        self.annotation_completions(doc, &file, &typed).into()
    }

    fn definition(&mut self, doc: &Document, at: openidea_plugin::Position) -> Vec<Location> {
        if doc.language != "php" { return Vec::new(); }
        let Some(cursor) = text::offset(&doc.text, at) else { return Vec::new() };
        let file = self.cached_scan(doc);
        let Some((annotation_tag, arg)) = php_scan::tag_and_arg_at(&file, &doc.text, cursor) else { return Vec::new() };
        if let Some(arg) = arg {
            return match self.annotation_arg_target(doc, &file, &arg) {
                Some(location) => vec![location],
                None => Vec::new(),
            };
        }
        let Some(fqn) = php_scan::resolve(&annotation_tag.name, &file) else { return Vec::new() };
        let fallback = crate::app::short_fallback_allowed(&annotation_tag.name, &file);
        match self.annotation_class_location(&doc.path, &fqn, fallback) {
            Some(location) => vec![location],
            None => Vec::new(),
        }
    }

    /// 装订线标记：定义行上的「N 处用法」（与 code-lenses 镜片同源数据，零远程）。
    /// 声明 line-markers 后 `refresh_line_markers` 方可用（API 1.24）——索引/缓存
    /// 更新后主动刷新，标记不再等下一次编辑才出现。
    fn line_markers(&mut self, doc: &Document) -> Vec<openidea_plugin::providers::LineMarker> {
        if doc.language != "php" {
            return Vec::new();
        }
        let defs = self.nav.borrow().defs_for_path(&doc.path);
        let mut out = Vec::new();
        for (key, sample) in defs {
            let name = match key.rsplit_once('#') {
                Some((_, name)) => name.to_string(),
                None => key.rsplit('\\').next().unwrap_or(&key).to_string(),
            };
            let count = self.nav.borrow().count_for_name(&name);
            if count == 0 {
                continue;
            }
            out.push(openidea_plugin::providers::LineMarker {
                line: sample.line_no.saturating_sub(1),
                icon: Some("navigate".into()),
                tooltip: format!("{name}：{count} 处用法"),
                target: None,
            });
        }
        out
    }

    fn code_actions(&mut self, doc: &Document, selection: openidea_plugin::Range) -> Vec<CodeAction> {
        if doc.language != "php" { return Vec::new(); }
        let file = self.cached_scan(doc);
        let mut actions = self.deprecated_rename_actions(doc, &file, selection);
        for tag in php_scan::all_doc_tags(&file, &doc.text) {
            let inner = byte_range(&doc.text, tag.start, tag.end);
            if !touches(selection, inner) {
                continue;
            }
            let Some(fqn) = php_scan::resolve(&tag.name, &file) else { continue };
            let short = php_scan::short_name(&fqn).to_string();
            let fallback = crate::app::short_fallback_allowed(&tag.name, &file);
            let Some(info) = self.class_info_cached(&doc.path, &short, Some(&fqn), fallback) else { continue };
            if fqn.eq_ignore_ascii_case(&info.fqn) {
                continue;
            }
            let class_fqn = info.fqn.clone();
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

impl ChinesePhpDocument {
    /// 诊断重算（去抖未命中时）：结果依赖暖缓存，预热写缓存后去抖表会被清空。
    fn compute_diagnostics(&mut self, doc: &Document) -> Vec<Diagnostic> {
        let file = self.cached_scan(doc);
        let mut out = Vec::new();
        // 弃用/移除函数警告（与注解无关，总在跑）
        out.extend(deprecated_diagnostics(doc, &file));
        // 大文件降档：只报内置弃用（本地查表），跳过用户态解析与注解诊断——
        // 生成/数据文件里没有可解析的用户符号，逐点入队只是噪声与后台浪费。
        if doc.text.len() > crate::app::LARGE_FILE_BYTES {
            return out;
        }
        // 用户代码弃用（@deprecated docblock / #[\Deprecated] 属性）
        out.extend(self.userland_deprecated_diagnostics(doc));
        // 未知注解只在「文档或项目在用注解」时才报：
        // 只对类名形态（首字母大写）告警（@fixme 等口头标记不报）；再看
        // 文档里有真注解类，或项目存在注解类落点（旧索引 is_empty 早退的
        // 等价探测）——不用注解的项目绝不刷屏。
        let mut unresolved: Vec<&php_scan::DocTag> = Vec::new();
        let mut doc_uses_annotations = false;
        let tags = php_scan::all_doc_tags(&file, &doc.text);
        for tag in &tags {
            if !tag_looks_like_class_ref(&tag.name) {
                continue;
            }
            let Some(fqn) = php_scan::resolve(&tag.name, &file) else { continue };
            let short = php_scan::short_name(&fqn).to_string();
            let fallback = crate::app::short_fallback_allowed(&tag.name, &file);
            if let Some(info) = self.class_info_cached(&doc.path, &short, Some(&fqn), fallback) {
                doc_uses_annotations |= info.is_annotation;
                continue;
            }
            let resolved = self.class_infos_cached(&doc.path, &short).iter().any(|c| {
                c.fqn.trim_start_matches('\\').eq_ignore_ascii_case(fqn.trim_start_matches('\\'))
            });
            if resolved {
                continue;
            }
            unresolved.push(tag);
        }
        if !unresolved.is_empty() && (doc_uses_annotations || self.project_uses_annotations(&doc.path)) {
            for tag in unresolved {
                out.push(
                    Diagnostic::new(
                        byte_range(&doc.text, tag.start, tag.end),
                        Severity::Warning,
                        format!("无法解析注解 `{}`", tag.name),
                    )
                    .code("unknown-annotation"),
                );
            }
        }
        out
    }
}

impl DiagnosticsProvider for ChinesePhpDocument {
    fn diagnostics(&mut self, doc: &Document) -> Vec<Diagnostic> {
        if doc.language != "php" { return Vec::new(); }
        // 输入去抖（VSCode 做法）：同版本短路 + 300ms 键入爆发期回缓存，键入风暴不再重算。
        if let Some(hit) = self.diag_debounced(&doc.path, doc.version) {
            return hit;
        }
        let out = self.compute_diagnostics(doc);
        self.diag_remember(&doc.path, doc.version, &out);
        out
    }
}

/// tag 名是否像类引用（短名首字母大写）：`Route` / `Assert\NotBlank` 是，
/// `fixme` / `noinspection` 之类的口头标记不是。
fn tag_looks_like_class_ref(name: &str) -> bool {
    php_scan::short_name(name.trim_start_matches('\\'))
        .chars()
        .next()
        .is_some_and(|c| c.is_uppercase())
}

/// PHP 内置函数补全：按已输入前缀匹配内置名，给出中文一句话说明。
fn builtin_completions(text: &str, cursor: usize) -> Vec<CompletionItem> {
    let b = text.as_bytes();
    let start = crate::support::text::word_start_before(b, cursor.min(b.len()));
    let typed = text.get(start..cursor.min(b.len())).unwrap_or_default();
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
/// 调用括号前的被调名与「全局函数调用」形态判定：语义见 `parse::call`（导航边提取共用）。
use crate::parse::call::{callee_name, is_global_call};

fn deprecated_diagnostics(doc: &Document, file: &crate::parse::php_scan::PhpScan) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let ix = crate::support::text::LineIndex::new(&doc.text);
    // 只扫代码区，跳过字符串/注释/heredoc，避免误报
    crate::support::text::for_each_call_paren(&doc.text, |paren| {
        if let Some((name_end, name)) = callee_name(&doc.text, paren)
            && let Some(info) = crate::content::deprecated::deprecated_function(name)
            // 只对全局函数调用报警：声明、`->`/`::` 同名方法（含 parent::）、
            // 变量可调用 `$name(`、导入别名都不算（审核 P2）。
            && is_global_call(&doc.text, name_end)
            && !file.imports.iter().any(|im| im.alias.eq_ignore_ascii_case(name))
            && !file.fn_imports.iter().any(|im| im.alias.eq_ignore_ascii_case(name))
        {
            out.push(
                Diagnostic::new(
                    ix.range(&doc.text, name_end, name_end + name.len()),
                    Severity::Warning,
                    format!("{} \u{60}{}\u{60}：{}", info.since, name, info.replacement),
                )
                .code("deprecated-function"),
            );
        }
        true
    });
    out
}


/// 项目符号补全：查当前文档类声明与项目符号索引，给出 docblock 摘要。
/// `file` 是调用方已缓存的扫描结果——补全逐键触发，这里不得再全文件重扫。
/// 返回（补全项, 是否被截断）——截断时上层标 `incomplete: true` 让宿主续问。
fn symbol_completions(app: &ChinesePhpDocument, file: &crate::parse::php_scan::PhpScan, text: &str, cursor: usize) -> (Vec<CompletionItem>, bool) {
    let b = text.as_bytes();
    let start = crate::support::text::word_start_before(b, cursor.min(b.len()));
    let typed = text.get(start..cursor.min(b.len())).unwrap_or_default();
    if typed.is_empty() { return (Vec::new(), false); }
    let lower = typed.to_ascii_lowercase();
    let mut items = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut truncated = false;

    // 1. 当前文档里的类/接口/trait/enum 声明（含 docblock 摘要）
    for class in &file.classes {
        if !class.name.to_ascii_lowercase().starts_with(&lower) { continue; }
        if !seen.insert(class.name.clone()) { continue; }
        let mut item = CompletionItem::new(&class.name, CompletionKind::Class);
        item.detail = Some(class.name.clone());
        if !class.doc.is_empty() { item.documentation = Some(class.doc.clone()); }
        item.sort_text = Some(format!("0{}", class.name));
        items.push(item);
    }
    // 2. 索引期事实表（跨文件，零远程）
    {
        let symbols = app.symbols_matching(typed, 16);
        // 查询恰好打满 16 条上限：项目符号可能还有更多 → 截断信号。
        if symbols.len() >= 16 {
            truncated = true;
        }
        for s in &symbols {
            if !s.name.to_ascii_lowercase().starts_with(&lower) { continue; }
            if !seen.insert(s.name.clone()) { continue; }
            let is_class = matches!(s.kind.as_str(), "class" | "interface" | "trait" | "enum");
            let mut item = CompletionItem::new(&s.name, if is_class { CompletionKind::Class } else { CompletionKind::Function });
            item.detail = Some(s.container.clone().unwrap_or_else(|| s.kind.clone()));
            item.sort_text = Some(format!("1{}", s.name));
            items.push(item);
            if items.len() >= 100 {
                truncated = true;
                break;
            }
        }
    }
    (items, truncated)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing)] // 测试断言的固定下标（结果数组取 [0]）
    use super::*;
    use openidea_plugin::indexing::DocumentIndexer;

    #[test]
    fn edge_builtin_completion_prefix_match() {
        let items = builtin_completions("<?php\nstrp", 12);
        let names: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert!(names.iter().any(|n| n.starts_with("strp")), "{names:?}");
        // 应有中文说明
        assert!(items.iter().any(|i| i.documentation.is_some()), "应给中文摘要");
    }

    #[test]
    fn line_markers_show_usage_counts_on_definitions() {
        // 装订线标记契约（0.6.0）：定义行上有用法计数即出标记（与镜片同源、零远程）。
        use openidea_plugin::mock::MockHost;
        let mock = MockHost::install();
        let mut app = crate::app::ChinesePhpDocument::default();
        app.nav.borrow_mut().record(
            "/project/src/A.php",
            vec![(
                "App\\A#run".to_string(),
                crate::app::UsageSample {
                    path: "/project/src/A.php".into(),
                    line_no: 3,
                    line: "function run() {}".into(),
                },
            )],
            vec![(
                "App\\A#run".to_string(),
                crate::app::UsageSample {
                    path: "/project/src/B.php".into(),
                    line_no: 9,
                    line: "$a->run();".into(),
                },
            )],
        );
        let doc = Document {
            language: "php".into(),
            path: "/project/src/A.php".into(),
            text: "<?php\nclass A {\n    function run() {}\n}\n".into(),
            ..Document::default()
        };
        let markers = app.line_markers(&doc);
        assert_eq!(markers.len(), 1, "定义行应出一个装订线标记");
        assert_eq!(markers[0].line, 2, "标记落在定义行（0-based）");
        assert!(markers[0].tooltip.contains("1 处用法"), "{}", markers[0].tooltip);
        // 非 PHP 文档不出标记
        let other = Document { language: "python".into(), ..doc.clone() };
        assert!(app.line_markers(&other).is_empty());
        drop(mock);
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
        let diags = deprecated_diagnostics(&doc, &crate::parse::php_scan::scan(&doc.text));
        assert!(diags.is_empty(), "字符串/注释内不应误报：{:?}", diags.iter().map(|d| &d.message).collect::<Vec<_>>());
    }

    #[test]
    fn edge_deprecated_still_finds_real_calls() {
        let doc = Document { language: "php".into(), text: "<?php\n$x = each($arr);\n".into(), ..Document::default() };
        let diags = deprecated_diagnostics(&doc, &crate::parse::php_scan::scan(&doc.text));
        assert_eq!(diags.len(), 1);
    }

    #[test]
    fn edge_symbol_completion_includes_local_class() {
        let _mock = openidea_plugin::mock::MockHost::install();
        let text = "<?php\n/** 订单服务 */\nclass OrderService {}\nOrd";
        let app = ChinesePhpDocument::default();
        let file = crate::parse::php_scan::scan(text);
        let (items, _truncated) = symbol_completions(&app, &file, text, text.len());
        let names: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert!(names.contains(&"OrderService"), "{names:?}");
        // 应带 docblock 摘要
        let it = items.iter().find(|i| i.label == "OrderService").unwrap();
        assert!(it.documentation.as_deref().unwrap_or("").contains("订单服务"), "{:?}", it.documentation);
    }

    #[test]
    fn edge_symbol_completion_no_prefix_empty() {
        let _mock = openidea_plugin::mock::MockHost::install();
        let app = ChinesePhpDocument::default();
        let text = "<?php\n(";
        let file = crate::parse::php_scan::scan(text);
        assert!(symbol_completions(&app, &file, text, 7).0.is_empty());
    }

    #[test]
    fn completion_list_marks_incomplete_when_symbol_query_saturates() {
        // 动态补全契约（API 1.16）：符号查询打满上限（结果可能不全）→ incomplete=true，
        // 宿主在用户继续输入时带新前缀续问；内置函数有限集恒完整。
        use openidea_plugin::mock::MockHost;
        let _mock = MockHost::install();
        let mut app = ChinesePhpDocument::default();
        // 灌入 20 个同前缀符号，让 symbols_matching("Svc", 16) 打满
        let defs: Vec<(String, crate::parse::facts::DefFact)> = (0..20)
            .map(|i| {
                let name = format!("Svc{i:02}");
                (
                    name.clone(),
                    crate::parse::facts::DefFact {
                        owner: "/project/src/svc.php".into(),
                        container: None,
                        path: "/project/src/svc.php".into(),
                        relative: "src/svc.php".into(),
                        range: openidea_plugin::Range::new(
                            openidea_plugin::Position::new(i, 0),
                            openidea_plugin::Position::new(i, 4),
                        ),
                        definition: crate::parse::source_docs::Definition {
                            signature: format!("function {name}() {{}}"),
                            doc: None,
                            deprecated: None,
                        },
                    },
                )
            })
            .collect();
        app.facts.borrow_mut().merge_defs("/project/src/svc.php", defs);
        let doc = Document {
            language: "php".into(),
            path: "/project/use.php".into(),
            text: "<?php\nSvc".into(),
            ..Document::default()
        };
        let list = app.completion_list(&doc, openidea_plugin::Position::new(1, 3), None);
        assert!(list.incomplete, "符号查询打满上限应标 incomplete");
        // 前缀更窄（唯一命中）时不再 incomplete
        let narrow = Document {
            language: "php".into(),
            path: "/project/use.php".into(),
            text: "<?php\nSvc03".into(),
            ..Document::default()
        };
        let list = app.completion_list(&narrow, openidea_plugin::Position::new(1, 5), None);
        assert!(!list.incomplete, "唯一命中不应标 incomplete");
    }

    #[test]
    fn edge_deprecated_diagnostics_finds_calls() {
        let doc = Document { language: "php".into(), text: "<?php\n$x = each($arr);\nmysql_query($sql);\nstrlen($s);\n".into(), ..Document::default() };
        let diags = deprecated_diagnostics(&doc, &crate::parse::php_scan::scan(&doc.text));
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
        let diags = deprecated_diagnostics(&doc, &crate::parse::php_scan::scan(&doc.text));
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
            let Some(start) = offset(&out, e.range.start) else { continue };
            let Some(end) = offset(&out, e.range.end) else { continue };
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
        seed_annotation_classes(&mut app, &[("src/Route.php", "Vendor\\Pkg\\Route")]);
        // 同长度：花括号形态靠去掉尾部 3 字节填充补偿
        let text1 = "<?php\nnamespace App;\n/** @Route */\nclass Demo {}\n//\n";
        let text2 = "<?php\nnamespace App {\n/** @Route */\nclass Demo {}\n}\n";
        assert_eq!(text1.len(), text2.len(), "复现条件：两次文本字节数相同");
        let doc1 = Document { path: "x.php".into(), language: "php".into(), version: 1, text: text1.into() };
        let doc2 = Document { path: "x.php".into(), language: "php".into(), version: 2, text: text2.into() };
        let _ = app.code_actions(&doc1, byte_range(text1, 0, text1.len()));
        let _ = app.code_actions(&doc2, byte_range(text2, 0, text2.len()));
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

    /// 编辑路径零远程的两段式：首查只入队（冷缓存），`warm_pending` 远程补齐后再查。
    /// 直接断言首查会把「冷缓存返回空」误当成业务行为，负例尤其会假通过。
    fn warm_then<T>(app: &mut ChinesePhpDocument, mut f: impl FnMut(&mut ChinesePhpDocument) -> T) -> T {
        // 事实由 seed_* 经 index() 填进事实表；请求路径纯本地读，无需预热回合。
        f(app)
    }

/// 经 index() 把注解类种进事实表：`(项目相对路径, FQN)` 列表。
        /// 经 index() 种一个类声明到事实表（旧测试用 MockHost 文件 + 符号索引，已随远程链删除）。
    fn index_class(app: &mut ChinesePhpDocument, rel: &str, ns: Option<&str>, name: &str, annotation: bool) {
        use openidea_plugin::indexing::{Document as IdxDoc, Symbol};
        use openidea_plugin::{Position, Range as Rng};
        let header = match ns {
            Some(ns) => format!("<?php\nnamespace {ns};\n"),
            None => "<?php\n".to_string(),
        };
        let marker = if annotation { "/** @Annotation */\n" } else { "" };
        let text = format!("{header}{marker}class {name} {{}}\n");
        let ns_lines = if ns.is_some() { 2 } else { 1 };
        app.mark_hot(&format!("/project/{rel}")); // 冷热分流：打开中的文件才建索引
        app.index(&IdxDoc {
            path: format!("/project/{rel}"),
            text,
            symbols: vec![Symbol {
                name: name.into(),
                kind: "class".into(),
                container: None,
                range: Rng::new(Position::new(ns_lines, 0), Position::new(ns_lines, name.len() as u32)),
            }],
        });
    }

fn seed_annotation_classes(app: &mut ChinesePhpDocument, classes: &[(&str, &str)]) {
        use openidea_plugin::indexing::{Document as IdxDoc, Symbol};
        use openidea_plugin::{Position, Range as Rng};
        for (rel_path, fqn) in classes {
            let short = php_scan::short_name(fqn);
            let ns = fqn.rsplit_once('\\').map(|(ns, _)| ns.to_string());
            let header = match &ns {
                Some(ns) => format!("<?php\nnamespace {ns};\n"),
                None => "<?php\n".to_string(),
            };
            let text = format!("{header}/** @Annotation */\nclass {short} {{}}\n");
            let ns_lines = if ns.is_some() { 2 } else { 1 };
            app.mark_hot(&format!("/project/{rel_path}")); // 冷热分流：打开中的文件才建索引
            app.index(&IdxDoc {
                path: format!("/project/{rel_path}"),
                text,
                symbols: vec![Symbol {
                    name: short.into(),
                    kind: "class".into(),
                    container: None,
                    range: Rng::new(
                        Position::new(ns_lines + 1, 0),
                        Position::new(ns_lines + 1, short.len() as u32),
                    ),
                }],
            });
        }
    }

    #[test]
    fn import_quickfix_skips_ambiguous_short_names() {
        // 两个同名注解类：短名不唯一时宁可不给导入快修，绝不写错 use。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_annotation_classes(&mut app, &[
            ("src/a/Route.php", "Vendor\\Pkg\\Route"),
            ("src/b/Route.php", "App\\Other\\Route"),
        ]);
        let text = "<?php\nnamespace App;\n/** @Route */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        let actions = warm_then(&mut app, |app| app.code_actions(&doc, byte_range(text, 0, text.len())));
        assert!(actions.is_empty(), "同名歧义时不得给导入快修：{actions:?}");
    }

    #[test]
    fn definition_resolves_annotation_class() {
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_annotation_classes(&mut app, &[("src/Route.php", "Vendor\\Pkg\\Route")]);
        let text = "<?php\nuse Vendor\\Pkg\\Route;\n/** @Route */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        let hits = warm_then(&mut app, |app| app.definition(&doc, openidea_plugin::Position::new(2, 6)));
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].path, "/project/src/Route.php", "{hits:?}");
        // 种子文件第 4 行（0 基）`class Route {}` 的名字处
        assert_eq!(hits[0].range.start.line, 3, "{:?}", hits[0].range);
    }

    #[test]
    fn annotation_completion_resolves_from_symbol_index() {
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_annotation_classes(&mut app, &[("src/Route.php", "Vendor\\Pkg\\Route")]);
        let text = "<?php\n/** @Ro */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        // `@Ro` 之后（第 2 行 0 基，`@` 在字符 4）
        let items = warm_then(&mut app, |app| app.completion(&doc, openidea_plugin::Position::new(1, 7), None));
        let route = items.iter().find(|i| i.label == "Route").expect("应补出 Route");
        assert_eq!(route.detail.as_deref(), Some("Vendor\\Pkg\\Route"), "{route:?}");
        assert!(!route.additional_edits.is_empty(), "应带 use 导入编辑：{route:?}");
    }

    #[test]
    fn annotation_completion_bare_at_uses_document_tags() {
        // 空前缀 `@` 查不到项目符号（API 空查询契约），靠当前文档已有注解引用兜底。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_annotation_classes(&mut app, &[("src/Route.php", "Vendor\\Pkg\\Route")]);
        let text = "<?php\n/**\n * @Route\n * @\n */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        let items = warm_then(&mut app, |app| app.completion(&doc, openidea_plugin::Position::new(3, 4), None));
        let names: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert!(names.contains(&"Route"), "{names:?}");
    }

    #[test]
    fn annotation_completion_puts_seen_annotations_first() {
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_annotation_classes(&mut app, &[
            ("src/Route.php", "Vendor\\Pkg\\Route"),
            ("src/Router.php", "Vendor\\Pkg\\Router"),
        ]);
        // 先解析 Router → 进「见过的注解」，排序应加成
        assert!(warm_then(&mut app, |app| app.class_info_cached("/project/use.php", "Router", Some("Router"), true)).is_some());
        let text = "<?php\n/** @Ro */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        let items = warm_then(&mut app, |app| app.completion(&doc, openidea_plugin::Position::new(1, 7), None));
        let router = items.iter().find(|i| i.label == "Router").expect("应补出 Router");
        let route = items.iter().find(|i| i.label == "Route").expect("应补出 Route");
        let (s_router, s_route) = (router.sort_text.as_deref().unwrap_or_default(), route.sort_text.as_deref().unwrap_or_default());
        assert!(s_router < s_route, "见过的 Router 应排在前面：{s_router:?} vs {s_route:?}");
    }

    #[test]
    fn unknown_annotation_stays_silent_without_annotation_project() {
        // 0.5.13 的「项目不用注解就不刷警告」回归：@fixme 不报，@Rout 也不报。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        let text = "<?php\n/**\n * @Rout\n * @fixme\n */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        let diags = app.diagnostics(&doc);
        assert!(diags.is_empty(), "不用注解的项目不应有任何注解警告：{:?}", diags.iter().map(|d| &d.message).collect::<Vec<_>>());
    }

    #[test]
    fn unknown_annotation_warns_class_like_tags_in_annotation_project() {
        // 项目里有注解类（事实表任一 @Annotation）→ 类名形态的未知 tag 报警，口头标记不报。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        index_class(&mut app, "src/MyAnnotation.php", None, "MyAnnotation", true);
        let text = "<?php\n/**\n * @Rout\n * @fixme\n */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        let diags = app.diagnostics(&doc);
        let messages: Vec<&str> = diags.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(diags.len(), 1, "{messages:?}");
        assert!(messages[0].contains("Rout"), "{messages:?}");
        drop(_mock);
    }

    #[test]
    fn unknown_annotation_warns_when_doc_uses_annotations() {
        // 现代布局（@Attribute 类）靠事实表：@Route 是真注解类 → @Typo 报警。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        index_class(&mut app, "src/Routing/Route.php", Some("Vendor\\Pkg"), "Route", true);
        let text = "<?php\n/**\n * @Route\n * @Typo\n */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        let diags = app.diagnostics(&doc);
        let messages: Vec<&str> = diags.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(diags.len(), 1, "{messages:?}");
        assert!(messages[0].contains("Typo"), "{messages:?}");
        drop(_mock);
    }

    #[test]
    fn completion_matches_qualified_name_prefix() {
        // 限定名输入（旧索引按 FQN 前缀匹配）：`@Vendor\Pkg\Rou` 仍应补出 Route。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_annotation_classes(&mut app, &[("src/Route.php", "Vendor\\Pkg\\Route")]);
        let text = "<?php\n/** @Vendor\\Pkg\\Rou */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        // `@Vendor\Pkg\Rou` 之后（第 2 行 0 基，`@` 在字符 4，输入到字符 19）
        let items = warm_then(&mut app, |app| app.completion(&doc, openidea_plugin::Position::new(1, 19), None));
        let names: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert!(names.contains(&"Route"), "{names:?}");
    }

    #[test]
    fn duplicate_symbol_entries_are_one_class() {
        // 索引重建期同一类可能出两条符号：不得误判「同名歧义」而丢掉导入快修。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_annotation_classes(&mut app, &[("src/Route.php", "Vendor\\Pkg\\Route")]);
        let mut dup = vec![];
        // set_symbols 会整体替换——手动塞两条同名同路径
        {
            let loc = Location {
                path: "/project/src/Route.php".into(),
                range: openidea_plugin::Range::new(
                    openidea_plugin::Position::new(3, 0),
                    openidea_plugin::Position::new(3, 5),
                ),
            };
            for _ in 0..2 {
                dup.push(openidea_plugin::SymbolInfo {
                    name: "Route".into(),
                    kind: "class".into(),
                    container: None,
                    location: loc.clone(),
                });
            }
        }
        _mock.set_symbols("/project", dup);
        let text = "<?php\nnamespace App;\n/** @Route */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        let actions = warm_then(&mut app, |app| app.code_actions(&doc, byte_range(text, 0, text.len())));
        assert_eq!(actions.len(), 1, "重复符号条目不得吃掉导入快修：{actions:?}");
    }

    /// 种一个**普通类**（非注解类）到事实表。
    fn seed_plain_class(app: &mut ChinesePhpDocument, rel_path: &str, fqn: &str) {
        let short = php_scan::short_name(fqn);
        let ns = fqn.rsplit_once('\\').map(|(ns, _)| ns.to_string());
        index_class(app, rel_path, ns.as_deref(), short, false);
    }

    #[test]
    fn explicit_qualified_ref_never_falls_back_to_unrelated_class() {
        // 审核 P2 复现：`@\Vendor\Route`（显式限定）不得落到无关的 Local\Route——
        // 定义不开错类，导入快修不得把限定名改写成 @Route（丢命名空间 + 伪装已解析）。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_plain_class(&mut app, "src/Local/Route.php", "Local\\Route");
        let text = "<?php\n/** @\\Vendor\\Route */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        let hits = app.definition(&doc, openidea_plugin::Position::new(1, 6));
        assert!(hits.is_empty(), "显式限定引用不得落到无关类：{hits:?}");
        let actions = app.code_actions(&doc, byte_range(text, 0, text.len()));
        assert!(actions.is_empty(), "显式限定且未解析的引用不得给导入快修：{actions:?}");
    }

    #[test]
    fn registry_resolves_fqn_exactly() {
        // 同短名不同命名空间：显式 FQN 只认精确命中，绝不落到无关类。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        index_class(&mut app, "src/Vendor/Route.php", Some("Vendor"), "Route", false);
        index_class(&mut app, "src/Vendor/Wrong.php", Some("Other"), "Wrong", false);
        let text1 = "<?php\n/** @\\Vendor\\Route */\nclass Demo {}\n";
        let doc1 = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text1.into() };
        let hits = app.definition(&doc1, openidea_plugin::Position::new(1, 6));
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].path, "/project/src/Vendor/Route.php", "{hits:?}");
        let text2 = "<?php\n/** @\\Vendor\\Wrong */\nclass Demo {}\n";
        let doc2 = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text2.into() };
        let hits2 = app.definition(&doc2, openidea_plugin::Position::new(1, 6));
        assert!(hits2.is_empty(), "Vendor\\Wrong 不存在，不得落到 Other\\Wrong：{hits2:?}");
        drop(_mock);
    }

    #[test]
    fn global_short_ref_resolves_global_class() {
        // 前导 `\\` 解析为全局名：`@\\Route` 精确命中全局类 Route。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        index_class(&mut app, "src/Route.php", None, "Route", false);
        let text = "<?php\nnamespace App;\n/** @\\Route */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        let hits = app.definition(&doc, openidea_plugin::Position::new(2, 6));
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].path, "/project/src/Route.php", "{hits:?}");
        let actions = app.code_actions(&doc, byte_range(text, 0, text.len()));
        assert!(actions.is_empty(), "已精确命中的全局引用不需要导入快修：{actions:?}");
        drop(_mock);
    }

    #[test]
    fn imported_but_missing_ref_never_retargets() {
        // 已通过 use 导入的引用必须精确命中：`use Vendor\Missing\Thing` 不得改指 Other\Thing。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_annotation_classes(&mut app, &[("src/Thing.php", "Other\\Thing")]);
        let text = "<?php\nuse Vendor\\Missing\\Thing;\n/** @Thing */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        let hits = warm_then(&mut app, |app| app.definition(&doc, openidea_plugin::Position::new(2, 5)));
        assert!(hits.is_empty(), "已导入引用不得改指同短名的无关类：{hits:?}");
        let actions = app.code_actions(&doc, byte_range(text, 0, text.len()));
        assert!(actions.is_empty(), "已导入引用不得被改写到无关类：{actions:?}");
    }

    #[test]
    fn explicit_qualified_ref_resolves_exact_fqn() {
        // 显式限定 + 精确命中仍然跳转/不弹快修（名字已经写对）。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_annotation_classes(&mut app, &[("src/Route.php", "Vendor\\Pkg\\Route")]);
        let text = "<?php\n/** @\\Vendor\\Pkg\\Route */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        let hits = warm_then(&mut app, |app| app.definition(&doc, openidea_plugin::Position::new(1, 6)));
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].path, "/project/src/Route.php", "{hits:?}");
        let actions = app.code_actions(&doc, byte_range(text, 0, text.len()));
        assert!(actions.is_empty(), "已精确命中的引用不需要导入快修：{actions:?}");
    }

    #[test]
    fn explicit_qualified_ref_unresolved_warns_when_project_uses_annotations() {
        // 未解析的显式引用不得「被当成已解析」：注解项目里要报 unknown-annotation。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_annotation_classes(&mut app, &[("src/MyAnnotation.php", "Vendor\\Pkg\\MyAnnotation")]);
        let text = "<?php\n/** @\\Vendor\\Route */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        let diags = warm_then(&mut app, |app| app.diagnostics(&doc));
        let messages: Vec<&str> = diags.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(diags.len(), 1, "{messages:?}");
        assert!(messages[0].contains("Vendor\\Route"), "{messages:?}");
    }

    #[test]
    fn unqualified_ref_short_fallback_only_to_annotation_classes() {
        // 唯一短名兜底只指向注解类（旧索引范围）：普通类 Local\Route 不得被当成注解导入。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_plain_class(&mut app, "src/Local/Route.php", "Local\\Route");
        let text = "<?php\nnamespace App;\n/** @Route */\nclass Demo {}\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        let hits = warm_then(&mut app, |app| app.definition(&doc, openidea_plugin::Position::new(2, 5)));
        assert!(hits.is_empty(), "普通类不是注解类，非限定引用不得兜底到它：{hits:?}");
        let actions = app.code_actions(&doc, byte_range(text, 0, text.len()));
        assert!(actions.is_empty(), "不得给普通类生成 Import annotation 快修：{actions:?}");
    }

    /// 项目符号 fixture：`@deprecated` 的 legacySend、`#[\Deprecated]` 的 oldSend、
    /// 类 Greeter 里 `@deprecated` 的 greet。
    fn seed_deprecated_project(app: &mut ChinesePhpDocument) {
        use openidea_plugin::indexing::{Document as IdxDoc, Symbol};
        use openidea_plugin::{Position, Range as Rng};
        let text = "<?php\n\
             /**\n\
              * 发验证码。\n\
              * @deprecated 用 newSend()\n\
              */\n\
             function legacySend() {}\n\
             \n\
             #[\\Deprecated(\"改用 send2()\")]\n\
             function oldSend() {}\n\
             \n\
             class Greeter {\n\
                 /** @deprecated 用 greet2() */\n\
                 public function greet() {}\n\
             }\n";
        let rng = |line: u32| Rng::new(Position::new(line, 0), Position::new(line, 1));
        app.mark_hot("/project/src/Legacy.php"); // 冷热分流：打开中的文件才建索引
        app.index(&IdxDoc {
            path: "/project/src/Legacy.php".into(),
            text: text.into(),
            symbols: vec![
                Symbol { name: "legacySend".into(), kind: "function".into(), container: None, range: rng(5) },
                Symbol { name: "oldSend".into(), kind: "function".into(), container: None, range: rng(8) },
                Symbol { name: "Greeter".into(), kind: "class".into(), container: None, range: rng(11) },
                Symbol { name: "greet".into(), kind: "method".into(), container: Some("Greeter".into()), range: rng(13) },
            ],
        });
    }

    #[test]
    fn userland_deprecated_bare_calls_warn_with_message() {
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_deprecated_project(&mut app);
        let doc = Document {
            path: "/project/use.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nlegacySend();\noldSend();\neach($x);\n".into(),
        };
        let diags = warm_then(&mut app, |app| app.diagnostics(&doc));
        let messages: Vec<&str> = diags.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(diags.len(), 3, "{messages:?}");
        assert!(
            diags.iter().any(|d| d.message.contains("legacySend") && d.message.contains("用 newSend()")),
            "{messages:?}"
        );
        assert!(
            diags.iter().any(|d| d.message.contains("oldSend") && d.message.contains("改用 send2()")),
            "{messages:?}"
        );
    }

    #[test]
    fn userland_deprecated_method_calls_match_receiver_class() {
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_deprecated_project(&mut app);
        let doc = Document {
            path: "/project/use.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nGreeter::greet();\n".into(),
        };
        let diags = warm_then(&mut app, |app| app.diagnostics(&doc));
        assert_eq!(diags.len(), 1, "{:?}", diags.iter().map(|d| &d.message).collect::<Vec<_>>());
        assert!(diags[0].message.contains("Greeter::greet()"), "{}", diags[0].message);
        assert!(diags[0].message.contains("用 greet2()"), "{}", diags[0].message);
    }

    #[test]
    fn userland_deprecated_skips_unresolvable_receivers() {
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_deprecated_project(&mut app);
        // $x 无类型提示，接收者解析不出：宁可漏报不误报
        let doc = Document {
            path: "/project/use.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\n$x->greet();\n".into(),
        };
        assert!(warm_then(&mut app, |app| app.diagnostics(&doc)).is_empty(), "接收者解析不出时不应误报");
    }

    #[test]
    fn userland_deprecated_resolves_this_property_chains() {
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        seed_deprecated_project(&mut app);
        // $this->g 的属性类型 Greeter 解析出接收者类 → 弃用方法告警（原漏报）
        let doc = Document {
            path: "/project/use.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nclass C {\n    private Greeter $g;\n    public function f() {\n        $this->g->greet();\n    }\n}\n".into(),
        };
        let diags = warm_then(&mut app, |app| app.diagnostics(&doc));
        assert_eq!(diags.len(), 1, "{:?}", diags.iter().map(|d| &d.message).collect::<Vec<_>>());
        assert!(diags[0].message.contains("Greeter::greet()"), "{}", diags[0].message);
    }

    #[test]
    fn deprecated_rename_quickfix_rewrites_call_name() {
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        let text = "<?php\nmbereg($p, $s);\neach($x);\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        let actions = app.code_actions(&doc, byte_range(text, 0, text.len()));
        // mbereg 有一键改名；each 需要改结构，不提供
        assert_eq!(actions.len(), 1, "{:?}", actions.iter().map(|a| &a.title).collect::<Vec<_>>());
        assert!(actions[0].title.contains("mb_ereg"), "{}", actions[0].title);
        let out = apply_edits(text, &actions[0].edits[0].1);
        assert_eq!(out, "<?php\nmb_ereg($p, $s);\neach($x);\n");

        // 选区不覆盖调用时不给动作
        let far = byte_range(text, text.len() - 1, text.len());
        assert!(app.code_actions(&doc, far).is_empty(), "选区外不该给 quickfix");
    }

    #[test]
    fn deprecated_edits_never_touch_method_calls() {
        // 审核 P2 夹具：`->`/`::` 方法调用与全局函数同名不等于全局函数
        //（查询构造器的 ->join()、集合的 ->each()），不给改名、不报弃用。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        let text = "<?php\n$query->join('users');\n$obj->mbereg($p);\n$collection->each($x);\nFoo::mbereg($p);\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        assert!(app.code_actions(&doc, byte_range(text, 0, text.len())).is_empty(), "方法调用不得给改名 quickfix");
        assert!(app.diagnostics(&doc).is_empty(), "同名方法不得报全局弃用");
    }

    #[test]
    fn deprecated_edits_skip_declarations_and_parent_static() {
        // 审核 P2 夹具（0.5.10 复测）：`function mbereg(` 是声明、`parent::mbereg(`
        // 是父类静态调用、`new mbereg(` 是构造——都不是全局内置调用；
        // 声明与 parent:: 同样不得触发内置弃用警告。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        let text = "<?php\nclass B extends A {\n    function mbereg($p) {}\n    public function f($p) {\n        parent::mbereg($p);\n        new mbereg($p);\n    }\n}\nfunction each($x) {}\nparent::each($x);\n";
        let doc = Document { path: "/project/use.php".into(), language: "php".into(), version: 1, text: text.into() };
        assert!(app.code_actions(&doc, byte_range(text, 0, text.len())).is_empty(), "声明/parent::/构造都不得给改名");
        assert!(app.diagnostics(&doc).is_empty(), "声明与 parent:: 不得报全局弃用");
    }

    #[test]
    fn deprecated_rename_only_offers_for_plain_global_calls() {
        // 审核三轮 P2 的形态全集：只有「裸全局调用」与前导 \ 的全限定全局才给改名。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();

        // 负例：同名的每一种非全局形态（含第三轮的变量可调用 `$mbereg(` 与导入别名）
        let neg = "<?php\n\
use function Vendor\\Lib\\tool as mbereg;\n\
$mbereg = fn($v) => $v;\n\
class B extends A {\n\
    function mbereg($p) {}\n\
    public function f($p) {\n\
        parent::mbereg($p);\n\
        $this->mbereg($p);\n\
        self::mbereg($p);\n\
        static::mbereg($p);\n\
        B::mbereg($p);\n\
        new mbereg($p);\n\
        Foo\\mbereg($p);\n\
        Foo\\Bar\\mbereg($p);\n\
    }\n\
}\n\
$$mbereg($p);\n\
mbereg($p);\n";
        let doc = Document { path: "/project/neg.php".into(), language: "php".into(), version: 1, text: neg.into() };
        let actions = app.code_actions(&doc, byte_range(neg, 0, neg.len()));
        assert!(actions.is_empty(), "非全局形态不得给改名：{:?}", actions.iter().map(|a| &a.title).collect::<Vec<_>>());

        // 正例：裸调用与前导 \ 的全限定全局调用
        let pos = "<?php\nmbereg($p, $s);\n\\mbereg($p, $s);\n";
        let doc = Document { path: "/project/pos.php".into(), language: "php".into(), version: 1, text: pos.into() };
        let actions = app.code_actions(&doc, byte_range(pos, 0, pos.len()));
        assert_eq!(actions.len(), 2, "{:?}", actions.iter().map(|a| &a.title).collect::<Vec<_>>());
    }

    /// 对抗夹具库：tests/fixtures/adversarial/*.php 每个文件头部以
    /// `// expect-code-actions: N` / `// expect-diagnostics: N` 声明预期。
    /// 审核者的复现夹具一律沉淀到这里（§5.2 第 11 项）。
    #[test]
    fn adversarial_fixtures_hold_the_line() {
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        let dir = format!("{}/tests/fixtures/adversarial", env!("CARGO_MANIFEST_DIR"));
        let mut seen = 0u32;
        for entry in std::fs::read_dir(&dir).expect("对抗夹具目录缺失") {
            let path = entry.expect("读取夹具失败").path();
            if path.extension().and_then(|e| e.to_str()) != Some("php") {
                continue;
            }
            seen += 1;
            let text = std::fs::read_to_string(&path).expect("读取夹具失败");
            let expect = |key: &str| -> usize {
                text.lines()
                    .find_map(|line| line.trim().strip_prefix(&format!("// {key}: ")))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0)
            };
            let doc = Document {
                path: format!("/project/{}", path.file_name().unwrap().to_string_lossy()),
                language: "php".into(),
                version: 1,
                text: text.clone(),
            };
            let actions = app.code_actions(&doc, byte_range(&text, 0, text.len()));
            assert_eq!(
                actions.len(),
                expect("expect-code-actions"),
                "{} 代码动作数不符：{:?}",
                path.display(),
                actions.iter().map(|a| &a.title).collect::<Vec<_>>()
            );
            let diags = app.diagnostics(&doc);
            assert_eq!(
                diags.len(),
                expect("expect-diagnostics"),
                "{} 诊断数不符：{:?}",
                path.display(),
                diags.iter().map(|d| &d.message).collect::<Vec<_>>()
            );
        }
        assert!(seen >= 6, "对抗夹具至少 6 个，当前 {seen}");
    }

    /// 确定性多字节 fuzz：CJK/语法片段混合喂扫描器与调用分类（UTF-8 切片
    /// panic 的行为级回归——已复发 3 次，lint 之外的兜底）。
    #[test]
    fn multibyte_fuzz_never_panics_in_call_paths() {
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        let pieces: [&str; 18] = [
            "态", "中", "文名", "a", "_x", "$", "\\", "function ", "mbereg", "each(",
            ")", ";", "\n", "<?php", "/**", "*/", "->", "::",
        ];
        let mut seed = 0x243F_6A88_85A3_08D3u64;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed
        };
        for round in 0..300u32 {
            let n = (next() % 20) as usize + 1;
            let mut text = String::new();
            for _ in 0..n {
                text.push_str(pieces[(next() % pieces.len() as u64) as usize]);
            }
            let _ = crate::parse::php_scan::scan(&text);
            let _ = crate::parse::php_scan::cursor_in_docblock(&text, (next() % (text.len() as u64 + 1)) as usize);
            for (i, _) in text.match_indices('(') {
                if let Some((start, name)) = callee_name(&text, i) {
                    let _ = is_global_call(&text, start);
                    let _ = crate::content::deprecated::deprecated_function(name);
                }
            }
            let doc = Document {
                path: format!("/project/fuzz-{round}.php"),
                language: "php".into(),
                version: round as u64,
                text: text.clone(),
            };
            let _ = app.code_actions(&doc, byte_range(&text, 0, text.len()));
            let _ = app.diagnostics(&doc);
        }
    }
}

