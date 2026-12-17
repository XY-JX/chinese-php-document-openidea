#![allow(clippy::indexing_slicing)] // 手写字节游标/行索引：越界由扫描器与有界循环排除（豁免政策见 lib.rs）
//! PHP 源码的轻量词法扫描（只服务本插件的注解支持）。
//!
//! 自研单遍状态机：跳过字符串 / heredoc / 注释（docblock 除外），抽出
//! 命名空间、`use` 导入、类声明与 docblock 里的 `@Name` 引用。不是完整
//! PHP 解析器，只覆盖插件需要的最小面。

/// PHPDoc 与静态分析工具的标准标签：`@` 后跟它们时不是注解类引用。
/// 只保留插件判定「是否为注解」真正会用到的常见项。
pub const STANDARD_DOC_TAGS: &[&str] = &[
    "api", "author", "category", "copyright", "covers", "deprecated",
    "example", "filesource", "global", "ignore", "inheritdoc", "internal",
    "license", "link", "method", "package", "param", "property",
    "property-read", "property-write", "return", "see", "since", "source",
    "subpackage", "throws", "todo", "uses", "var", "version",
    // 静态分析工具常用前缀标签
    "phpstan", "psalm", "phpcs",
];

/// 一条 `use` 导入：`use A\B as C;` → fqn="A\B", alias="C"。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    pub fqn: String,
    pub alias: String,
    /// 导入名在源码中的字节区间 `[at, end)`（导航锚点）；`(0, 0)` = 不提供锚点。
    pub at: usize,
    pub end: usize,
}

/// 一个类声明（class / interface / trait / enum）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassDecl {
    pub name: String,
    /// 类名首字节偏移。
    pub name_at: usize,
    /// 紧邻 docblock 的首段摘要。
    pub doc: String,
    /// 带 `#[Attribute]`，或 docblock 里有 `@Annotation`。
    pub is_annotation: bool,
    /// `extends` / `implements` / trait `use` 的目标名（原样，可含 `\`），导航别名用。
    pub parents: Vec<String>,
}

/// docblock 里一个 `@Name` 引用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocTag {
    /// 原样名（可含前导 `\`）。
    pub name: String,
    pub start: usize,
    pub end: usize,
}

/// docblock 里的一个参数项（`@Route("/x", name="a")` 中的 `"/x"` 或 `name="a"`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocArg {
    pub key: Option<String>,
    pub value: String,
    pub start: usize,
    pub end: usize,
}

/// 扫描过程中的作用域：只有命名空间级的 `use` 才是导入声明。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Namespace,
    Class,
    Function,
    Other,
}

/// 扫描结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhpScan {
    /// 命名空间（不含 `namespace` 关键字与结尾 `;`）。
    pub namespace: Option<String>,
    /// 导入表：alias（小写）→ 完整名。
    pub imports: Vec<Import>,
    /// 函数/常量导入登记（`use function`/`use const`）：不进类导入表（0.5.3 约定），
    /// 但改名 quickfix/弃用诊断要据此排除导入别名（`use function X\y as mbereg`）。
    pub fn_imports: Vec<Import>,
    /// 新 `use` 的安全插入点（开放标签 / `declare` / `namespace` / 已有 `use` 之后）。
    /// `None` = 找不到安全点，应拒绝生成导入编辑。
    pub import_at: Option<usize>,
    pub classes: Vec<ClassDecl>,
    /// 所有 docblock 的字节区间 `[start, end)`。
    pub docblocks: Vec<(usize, usize)>,
    /// 最近一个父类名（`extends X`）。
    pub extends: Option<String>,
}

/// 扫描 PHP 源码。
pub fn scan(text: &str) -> PhpScan {
    let b = text.as_bytes();
    let mut out = PhpScan { import_at: None, ..PhpScan::default() };
    let mut i = 0usize;
    let mut doc_start = 0usize;
    let mut pending_doc = String::new();
    // 作用域跟踪：use 只有在命名空间级才是导入；类体的 trait use、闭包 use 都不是。
    let mut scope: Vec<Scope> = Vec::new();
    let mut pending_scope: Option<Scope> = None;
    // function(...) 之后、{ 之前出现的 use 是闭包捕获，不是导入。
    let mut closure_sig = false;

    while i < b.len() {
        // 跳过空白
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // 行注释
        if b[i] == b'#' || (b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // docblock 或块注释
        if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            let start = i;
            i += 2;
            let is_doc = i < b.len() && b[i] == b'*';
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            let end = (i + 2).min(b.len());
            if is_doc {
                out.docblocks.push((start, end));
                doc_start = start;
                pending_doc = text[start..end].to_string();
            }
            i = end;
            continue;
        }
        // 单/双引号字符串
        if b[i] == b'\'' || b[i] == b'"' {
            i = skip_string(b, i);
            continue;
        }
        // heredoc / nowdoc
        if b[i] == b'<' && text[i..].starts_with("<<<") {
            i = skip_heredoc(text, i);
            continue;
        }
        // PHP 开放标签：其后是 use 导入的安全插入起点。
        if b[i] == b'<' && (text[i..].starts_with("<?php") || text[i..].starts_with("<?=")) {
            i = if text[i..].starts_with("<?php") { i + 5 } else { i + 3 };
            out.import_at = Some(i);
            continue;
        }

        // 花括号：作用域入栈/出栈；{ 消耗 pending 作用域
        if b[i] == b'{' {
            scope.push(pending_scope.take().unwrap_or(Scope::Other));
            closure_sig = false;
            i += 1;
            continue;
        }
        if b[i] == b'}' {
            scope.pop();
            i += 1;
            continue;
        }

        // 关键词识别
        let word_start = i;
        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'\\' || b[i] >= 128) {
            i += 1;
        }
        if i == word_start {
            i += 1;
            continue;
        }
        let word = &text[word_start..i];

        // namespace X; 或 namespace X\Y {
        if word == "namespace" {
            i = skip_ws(b, i);
            let ns_start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'\\' || b[i] >= 128) {
                i += 1;
            }
            if i > ns_start {
                out.namespace = Some(text[ns_start..i].trim_end_matches('\\').to_string());
            }
            // namespace 声明结尾（; 或 {）之后是 use 的插入点。
            i = skip_ws(b, i);
            if i < b.len() && (b[i] == b';' || b[i] == b'{') {
                if b[i] == b'{' {
                    // namespace X { }：作用域在 { 处入栈，
                    // use 必须插在 { 之后（块内），否则落在命名空间外。
                    pending_scope = Some(Scope::Namespace);
                    out.import_at = Some(i + 1);
                    continue;
                }
                i += 1;
            }
            out.import_at = Some(i);
            continue;
        }

        // declare(strict_types=1); 跳过整条，插入点顺延到其后。
        if word == "declare" {
            i = skip_to_semicolon(b, i);
            out.import_at = Some(i);
            continue;
        }

        // use 只有在命名空间级（栈空或栈顶为 namespace）才是导入声明；
        // 类体里的 trait use、闭包签名里的 use 都不进导入表、不动插入点。
        if word == "use" {
            let at_namespace_level = scope.last().is_none_or(|s| matches!(s, Scope::Namespace));
            if at_namespace_level && !closure_sig {
                i = parse_use(text, b, i, &mut out);
            } else {
                // 类体里的 trait use：目标名进 parents（导航别名 `Class#` → `Trait#`）。
                let names = if matches!(scope.last(), Some(Scope::Class)) && !closure_sig {
                    name_list(text, b, i).0
                } else {
                    Vec::new()
                };
                i = skip_non_import_use(b, i);
                if !names.is_empty()
                    && let Some(cls) = out.classes.last_mut()
                {
                    cls.parents.extend(names);
                }
            }
            continue;
        }

        // class / interface / trait / enum 名 [extends X] ...
        if matches!(word, "class" | "interface" | "trait" | "enum") {
            i = skip_ws(b, i);
            let name_start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] >= 128) {
                i += 1;
            }
            if i > name_start {
                let name = text[name_start..i].to_string();
                // 检查是否是注解类：附近有 #[Attribute]，或 docblock 含 @Annotation
                let is_annotation = pending_doc.contains("@Annotation")
                    || text[..word_start].trim_end().ends_with(']')
                        && text[..word_start].contains("#[Attribute");
                // extends / implements（enum 备份类型 `: string` 先跳过）。
                // 名单全部进 parents：导航别名 `Class#` → `Target#`。
                let mut j = skip_ws(b, i);
                if j < b.len() && b[j] == b':' {
                    j += 1;
                    j = skip_ws(b, j);
                    while j < b.len() && (name_byte(b[j]) || b[j] == b'|') {
                        j += 1;
                    }
                }
                let mut parents = Vec::new();
                for kw in ["extends", "implements"] {
                    let kw_at = skip_ws(b, j);
                    if text[kw_at..].starts_with(kw)
                        && b.get(kw_at + kw.len()).is_some_and(|c| c.is_ascii_whitespace())
                    {
                        let (names, next) = name_list(text, b, kw_at + kw.len());
                        if kw == "extends" && let Some(first) = names.first() {
                            out.extends = Some(first.clone());
                        }
                        parents.extend(names);
                        j = next;
                    }
                }
                out.classes.push(ClassDecl {
                    name,
                    name_at: name_start,
                    doc: summary(&pending_doc),
                    is_annotation,
                    parents,
                });
                pending_scope = Some(Scope::Class);
            }
            pending_doc.clear();
            continue;
        }

        // function 名(...) {...} 或闭包 function (...) use (...) {...}
        if word == "function" {
            pending_scope = Some(Scope::Function);
            let after = skip_ws(b, i);
            if after < b.len() && b[after] == b'(' {
                closure_sig = true;
            }
            continue;
        }

        // 其他词：清掉 pending doc（非类声明，docblock 不属于类）
        if !word.is_empty() {
            // 保留 docblock 直到遇到 class 关键字；中间的属性/函数声明会清掉
            if !matches!(word, "public" | "private" | "protected" | "static" | "final" | "abstract" | "readonly" | "function" | "const") {
                // 保留 pending_doc，直到类或丢弃
            }
        }
    }
    // 丢弃未配对的 docblock
    let _ = doc_start;
    out
}

/// 解析 `use` 子句，返回新位置。
///
/// 三种形态：`use function/const X;`（不入类导入表，只推进插入点）、
/// 分组 `use A\{B, C as D};`、多名字 `use A\B as C, D\E;`。
fn parse_use(text: &str, b: &[u8], mut i: usize, out: &mut PhpScan) -> usize {
    i = skip_ws(b, i);
    // use function xxx / use const xxx：函数/常量导入，不是类导入——只登记名字/别名。
    for kw in ["function", "const"] {
        if text[i..].starts_with(kw) {
            let after = i + kw.len();
            if after >= b.len() || b[after].is_ascii_whitespace() {
                let end = text[i..].find(';').map(|p| i + p).unwrap_or(b.len());
                // 改名 quickfix/弃用诊断靠别名登记排除「导入别名当全局调用」（审核 P2）。
                for item in text[after..end].split(',') {
                    let item = item.replace('{', "");
                    let item = item.trim().trim_end_matches('}').trim();
                    if item.is_empty() {
                        continue;
                    }
                    let (fqn, alias) = match item.rsplit_once(" as ") {
                        Some((fqn, alias)) => (fqn.trim().to_string(), alias.trim().to_string()),
                        None => {
                            let fqn = item.trim_start_matches('\\').to_string();
                            let alias = fqn.rsplit('\\').next().unwrap_or(&fqn).to_string();
                            (fqn, alias)
                        }
                    };
                    out.fn_imports.push(Import { fqn, alias, at: 0, end: 0 });
                }
                i = skip_to_semicolon(b, i);
                out.import_at = Some(i);
                return i;
            }
        }
    }
    // 分组 use：use A\{B, C as D};
    let ns_start = i;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'\\' || b[i] >= 128) {
        i += 1;
    }
    let prefix_end = i;
    let prefix = text[ns_start..i].trim_end_matches('\\').to_string();
    i = skip_ws(b, i);
    if i < b.len() && b[i] == b'{' {
        i += 1;
        loop {
            i = skip_ws(b, i);
            let item_start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'\\' || b[i] >= 128) {
                i += 1;
            }
            if i == item_start {
                break;
            }
            let mut fqn = text[item_start..i].trim_start_matches('\\').to_string();
            let name_end = i;
            if !prefix.is_empty() {
                fqn = format!("{prefix}\\{fqn}");
            }
            i = skip_ws(b, i);
            let mut alias = fqn.rsplit('\\').next().unwrap_or(&fqn).to_string();
            if text[i..].starts_with("as") {
                i += 2;
                i = skip_ws(b, i);
                let alias_start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                if i > alias_start {
                    alias = text[alias_start..i].to_string();
                }
            }
            out.imports.push(Import { fqn, alias, at: item_start, end: name_end });
            i = skip_ws(b, i);
            if i < b.len() && b[i] == b',' {
                i += 1;
                continue;
            }
            break;
        }
        // 跳到组的右花括号后
        while i < b.len() && b[i] != b'}' {
            i += 1;
        }
        i = (i + 1).min(b.len());
        i = skip_to_semicolon(b, i);
        out.import_at = Some(i);
        return i;
    }
    // 多名字 use：use A\B [as C], D\E [as F];
    if !prefix.is_empty() {
        let first = prefix.trim_start_matches('\\').to_string();
        let mut alias = first.rsplit('\\').next().unwrap_or(&first).to_string();
        if text[i..].starts_with("as") {
            i += 2;
            i = skip_ws(b, i);
            let alias_start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            if i > alias_start {
                alias = text[alias_start..i].to_string();
            }
        }
        out.imports.push(Import { fqn: first, alias, at: ns_start, end: prefix_end });
        // 后续逗号分隔的名字
        loop {
            i = skip_ws(b, i);
            if i >= b.len() || b[i] != b',' {
                break;
            }
            i += 1;
            i = skip_ws(b, i);
            let item_start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'\\' || b[i] >= 128) {
                i += 1;
            }
            if i == item_start {
                break;
            }
            let fqn = text[item_start..i].trim_start_matches('\\').trim_end_matches('\\').to_string();
            let name_end = i;
            i = skip_ws(b, i);
            let mut alias = fqn.rsplit('\\').next().unwrap_or(&fqn).to_string();
            if text[i..].starts_with("as") {
                i += 2;
                i = skip_ws(b, i);
                let alias_start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                if i > alias_start {
                    alias = text[alias_start..i].to_string();
                }
            }
            out.imports.push(Import { fqn, alias, at: item_start, end: name_end });
        }
    }
    i = skip_to_semicolon(b, i);
    out.import_at = Some(i);
    i
}

fn skip_non_import_use(b: &[u8], mut i: usize) -> usize {
    i = skip_ws(b, i);
    // 闭包捕获 use ($a, $b)：跳过括号组后停，后续 { 由主循环处理。
    if i < b.len() && b[i] == b'(' {
        let mut depth = 0usize;
        while i < b.len() {
            if b[i] == b'(' { depth += 1; }
            if b[i] == b')' {
                depth = depth.saturating_sub(1);
                i += 1;
                if depth == 0 { return i; }
                continue;
            }
            i += 1;
        }
        return i;
    }
    // trait 组合 use T { ... } 或 use T;：跳到语句结束。
    let mut depth = 0usize;
    while i < b.len() {
        match b[i] {
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                i += 1;
                if depth == 0 { return i; }
            }
            b';' if depth == 0 => return i + 1,
            b'\'' | b'"' => {
                i = skip_string(b, i);
                continue;
            }
            _ => i += 1,
        }
    }
    i
}

/// 名字字节：标识符/限定名字符（含多字节 UTF-8 与 `\`）。
fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'\\' || b >= 128
}

/// 逗号分隔的名字清单：`(名字列表, 新位置)`；清单为空表示未消费。
fn name_list(text: &str, b: &[u8], mut i: usize) -> (Vec<String>, usize) {
    let mut out = Vec::new();
    loop {
        i = skip_ws(b, i);
        let start = i;
        while i < b.len() && name_byte(b[i]) {
            i += 1;
        }
        if i == start {
            break;
        }
        out.push(text[start..i].to_string());
        let save = i;
        i = skip_ws(b, i);
        if i < b.len() && b[i] == b',' {
            i += 1;
            continue;
        }
        i = save;
        break;
    }
    (out, i)
}

fn skip_to_semicolon(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i] != b';' {
        i += 1;
    }
    (i + 1).min(b.len())
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn skip_string(b: &[u8], mut i: usize) -> usize {
    let quote = b[i];
    i += 1;
    while i < b.len() {
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        if b[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    i
}

fn skip_heredoc(text: &str, i: usize) -> usize {
    // <<<LABEL 或 <<<'LABEL' 或 <<<"LABEL"
    let after = &text[i + 3..];
    let trimmed = after.trim_start();
    let label_start = i + 3 + (after.len() - trimmed.len());
    let b = text.as_bytes();
    let mut j = label_start;
    if j < b.len() && (b[j] == b'\'' || b[j] == b'"') {
        j += 1;
        while j < b.len() && b[j] != b'\'' && b[j] != b'"' {
            j += 1;
        }
    }
    let label = text[label_start..j].trim_matches(['\'', '"']).to_string();
    // 找行首 LABEL;
    let mut k = j;
    while k < b.len() {
        if b[k] == b'\n' {
            let line_start = k + 1;
            let mut m = line_start;
            while m < b.len() && (b[m] == b' ' || b[m] == b'\t') {
                m += 1;
            }
            if text[m..].starts_with(&label) {
                let after_label = m + label.len();
                if after_label >= b.len()
                    || b[after_label] == b';'
                    || b[after_label] == b'\n'
                    || b[after_label] == b'\r'
                {
                    return (after_label + 1).min(b.len());
                }
            }
            k = line_start;
            continue;
        }
        k += 1;
    }
    b.len()
}

/// docblock 首段摘要（去掉 `*` 前导与标签行）。
pub fn summary(doc: &str) -> String {
    let mut out = String::new();
    for line in doc.lines() {
        let line = line.trim();
        let line = line.trim_start_matches('/').trim_start_matches('*').trim();
        let line = line.trim_end_matches('*').trim_end_matches('/').trim();
        if line.is_empty() || line.starts_with('@') {
            if !out.is_empty() {
                break;
            }
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(line);
    }
    out
}


/// docblock 区间内所有 `@Name` 引用。
pub fn doc_tags(text: &str, start: usize, end: usize) -> Vec<DocTag> {
    let slice = &text[start..end.min(text.len())];
    let mut out = Vec::new();
    let b = slice.as_bytes();
    let mut i = 0usize;
    while i + 1 < b.len() {
        if b[i] == b'@' && (i == 0 || b[i - 1].is_ascii_whitespace() || b[i - 1] == b'*') {
            let name_start = i + 1;
            let mut j = name_start;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] == b'-' || b[j] == b'\\' || b[j] >= 128) {
                j += 1;
            }
            if j > name_start {
                let name = slice[name_start..j].to_string();
                if !is_standard_tag(&name) {
                    out.push(DocTag {
                        name,
                        start: start + name_start,
                        end: start + j,
                    });
                }
            }
            i = j;
            continue;
        }
        i += 1;
    }
    out
}

/// 全文 docblock 里的所有注解引用。
pub fn all_doc_tags(scanned: &PhpScan, text: &str) -> Vec<DocTag> {
    let mut out = Vec::new();
    for (s, e) in &scanned.docblocks {
        out.extend(doc_tags(text, *s, *e));
    }
    out
}

fn is_standard_tag(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("phpstan-") || lower.starts_with("psalm-") {
        return true;
    }
    STANDARD_DOC_TAGS.contains(&lower.as_str())
}

/// 光标处的注解名引用（含参数则返回参数）。
pub fn tag_and_arg_at(scanned: &PhpScan, text: &str, cursor: usize) -> Option<(DocTag, Option<DocArg>)> {
    for (s, e) in &scanned.docblocks {
        if cursor < *s || cursor >= *e {
            continue;
        }
        let tags = doc_tags(text, *s, *e);
        for tag in &tags {
            if cursor >= tag.start && cursor <= tag.end {
                return Some((tag.clone(), None));
            }
        }
        for tag in &tags {
            if let Some(arg) = arg_at(text, tag, cursor) {
                return Some((tag.clone(), Some(arg)));
            }
        }
        return None;
    }
    None
}

/// 注解名后的参数列表里，`cursor` 落在哪个参数。
pub fn arg_at(text: &str, tag: &DocTag, cursor: usize) -> Option<DocArg> {
    // 找 `(` … `)`
    let after = &text[tag.end..];
    let open_rel = after.find('(')?;
    let open = tag.end + open_rel + 1;
    let close = text[open..].find(')').map(|r| open + r)?;
    if cursor < open || cursor > close {
        return None;
    }
    // 按逗号切分顶层参数
    let inner = &text[open..close];
    let base = open;
    let mut depth = 0usize;
    let mut in_str: Option<u8> = None;
    let mut start = 0usize;
    for (idx, ch) in inner.char_indices() {
        let bch = ch as u8;
        if let Some(q) = in_str {
            if bch == b'\\' {
                continue;
            }
            if bch == q {
                in_str = None;
            }
            continue;
        }
        match bch {
            b'\'' | b'"' => in_str = Some(bch),
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                if let Some(arg) = parse_arg(text, base + start, base + idx, cursor) {
                    return Some(arg);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    parse_arg(text, base + start, base + inner.len(), cursor)
}

fn parse_arg(text: &str, start: usize, end: usize, cursor: usize) -> Option<DocArg> {
    if cursor < start || cursor > end {
        return None;
    }
    let seg = text[start..end].trim();
    if seg.is_empty() {
        return None;
    }
    let eq = seg.find('=').filter(|_| !seg.starts_with('"') && !seg.starts_with('\''));
    let (key, value) = match eq {
        Some(pos) => (Some(seg[..pos].trim().to_string()), seg[pos + 1..].trim().to_string()),
        None => (None, seg.to_string()),
    };
    Some(DocArg { key, value, start, end })
}

/// 补全用：`@` 之后已输入的前缀（返回插入点与前缀）。
pub fn tag_prefix(scanned: &PhpScan, text: &str, cursor: usize) -> Option<(usize, String)> {
    for (s, e) in &scanned.docblocks {
        if cursor < *s || cursor > *e {
            continue;
        }
        // 向前找 `@`
        let before = &text[*s..cursor];
        let at_rel = before.rfind('@')?;
        let name_start = *s + at_rel + 1;
        let typed = &text[name_start..cursor];
        // 前缀里不能有空白/括号
        if typed.chars().any(|c| c.is_whitespace() || c == '(' || c == ')') {
            return None;
        }
        return Some((name_start, typed.to_string()));
    }
    None
}

/// 注解名字符串的解析：短名 + 导入表 → 全限定名。
/// 前导 `\` 是全局限定名（不查导入、不按命名空间补全）；
/// 含 `\` 的限定名按原样返回；短名查导入表，再按命名空间补全。
pub fn resolve(name: &str, scan: &PhpScan) -> Option<String> {
    if let Some(global) = name.strip_prefix('\\') {
        return Some(global.to_string());
    }
    if name.contains('\\') {
        return Some(name.to_string());
    }
    // 短名：先查导入表
    for im in &scan.imports {
        if im.alias.eq_ignore_ascii_case(name) {
            return Some(im.fqn.clone());
        }
    }
    // 再按命名空间
    match scan.namespace.as_deref() {
        Some(ns) if !ns.is_empty() => Some(format!("{ns}\\{name}")),
        _ => Some(name.to_string()),
    }
}

/// 该全限定名是否已被导入。
pub fn is_imported(scan: &PhpScan, fqn: &str) -> bool {
    let want = fqn.trim_start_matches('\\');
    scan.imports.iter().any(|im| im.fqn.trim_start_matches('\\').eq_ignore_ascii_case(want))
}

/// 导入计划：插入名与可选 `use` 语句。
pub struct ImportPlan {
    pub insert_text: String,
    pub statement: Option<String>,
}

/// 为 `fqn` 计算导入：短名无冲突则直接用短名，否则起别名。
pub fn plan_import(scan: &PhpScan, fqn: &str) -> ImportPlan {
    let short = short_name(fqn).to_string();
    // 已以某别名导入则复用
    for im in &scan.imports {
        if im.fqn.eq_ignore_ascii_case(fqn) {
            return ImportPlan { insert_text: im.alias.clone(), statement: None };
        }
    }
    // 短名未被占用则用短名
    let taken = scan.imports.iter().any(|im| im.alias.eq_ignore_ascii_case(&short));
    if !taken {
        return ImportPlan {
            insert_text: short,
            statement: Some(format!("use {fqn};")),
        };
    }
    // 起别名：短名后缀数字
    let mut n = 2;
    loop {
        let alias = format!("{short}{n}");
        if !scan.imports.iter().any(|im| im.alias.eq_ignore_ascii_case(&alias)) {
            return ImportPlan {
                insert_text: alias.clone(),
                statement: Some(format!("use {fqn} as {alias};")),
            };
        }
        n += 1;
    }
}

/// 全限定名的短名部分。
pub fn short_name(fqn: &str) -> &str {
    fqn.rsplit('\\').next().unwrap_or(fqn)
}

/// 补全候选项与已输入前缀是否匹配（短名或全名，忽略大小写）。
pub fn name_matches(short: &str, fqn: &str, typed: &str, scan: &PhpScan) -> bool {
    if typed.is_empty() {
        return true;
    }
    if short.to_ascii_lowercase().starts_with(&typed.to_ascii_lowercase()) {
        return true;
    }
    if fqn.to_ascii_lowercase().starts_with(&typed.trim_start_matches('\\').to_ascii_lowercase()) {
        return true;
    }
    // 已导入的别名也匹配
    for im in &scan.imports {
        if im.fqn.eq_ignore_ascii_case(fqn)
            && im.alias.to_ascii_lowercase().starts_with(&typed.to_ascii_lowercase())
        {
            return true;
        }
    }
    false
}

/// 函数定义位置：`function name`。
pub fn function_at(text: &str, name: &str) -> Option<usize> {
    let pattern = format!("function {name}");
    text.find(&pattern).map(|at| at + "function ".len())
}

/// 类声明位置：`class Name` / `interface Name` / `trait Name` / `enum Name`。
pub fn class_at(text: &str, name: &str) -> Option<usize> {
    for kw in ["class", "interface", "trait", "enum"] {
        let pattern = format!("{kw} {name}");
        if let Some(at) = text.find(&pattern) {
            return Some(at + kw.len() + 1);
        }
    }
    None
}

/// 去掉字符串两侧引号。
pub fn unquote(s: &str) -> Option<String> {
    let s = s.trim();
    if s.len() >= 2 {
        let b = s.as_bytes();
        if (b[0] == b'\'' && b[s.len() - 1] == b'\'') || (b[0] == b'"' && b[s.len() - 1] == b'"') {
            return Some(s[1..s.len() - 1].to_string());
        }
    }
    None
}

/// 廉价判定光标是否在 docblock 内（不全文扫描，供悬浮热路径前置过滤）。
///
/// 向前找最近的 /** 与 */ ：/** 在 */ 之后（或没有 */）则在 docblock 内。
///
/// 只回看 4 KiB 窗口（docblock 通常很小），把热路径从 O(n) 降到 O(窗口)。
/// 字符串里的伪 docblock 可能误判为「在内」，但不会漏判——误判只多走一次
/// 完整解析，不影响正确性；漏判才会丢功能（超大 docblock >4KiB 时）。
pub fn cursor_in_docblock(text: &str, cursor: usize) -> bool {
    // 窗口边界都落字符边界：按字节截窗会切穿多字节字符直接 panic（0.5.10 崩溃报告）。
    let end = text.floor_char_boundary(cursor.min(text.len()));
    let start = text.floor_char_boundary(end.saturating_sub(4096));
    let before = &text[start..end];
    let open = before.rfind("/**");
    let close = before.rfind("*/");
    match (open, close) {
        (Some(o), Some(c)) => o > c,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_in_docblock_window_never_splits_chars() {
        // 0.5.10 崩溃报告：窗口起点按字节算（end-4096）落在汉字中间直接 panic。
        let code = format!("<?php\n{}", "态".repeat(3000));
        assert!(!cursor_in_docblock(&code, code.len()), "代码区光标不在 docblock 内");
        let in_doc = format!("<?php\n/**\n * {}\n */\nfoo();\n", "语".repeat(100));
        assert!(cursor_in_docblock(&in_doc, 12), "docblock 内光标应判定在内");
    }

    #[test]
    fn registers_function_and_const_imports() {
        // use function/use const 不进类导入表，但别名要登记（改名 quickfix 排蔽用）。
        let text = "<?php\nuse function Vendor\\Lib\\tool as mbereg;\nuse function A\\{b, c as d};\nuse const Vendor\\FLAG as mbereg_c;\n";
        let s = scan(text);
        let aliases: Vec<&str> = s.fn_imports.iter().map(|im| im.alias.as_str()).collect();
        assert_eq!(aliases, ["mbereg", "b", "d", "mbereg_c"], "{:?}", s.fn_imports);
        assert!(s.imports.is_empty(), "函数/常量导入不进类导入表");
    }

    #[test]
    fn parses_namespace_and_imports() {
        let text = "<?php\nnamespace App\\Console;\n\nuse App\\Log\\Logger;\nuse App\\Route as R;\nuse App\\{A, B as C};\n\nclass Foo {}\n";
        let s = scan(text);
        assert_eq!(s.namespace.as_deref(), Some("App\\Console"));
        assert_eq!(s.imports.len(), 4);
        assert!(s.imports.iter().any(|im| im.fqn == "App\\Log\\Logger" && im.alias == "Logger"));
        assert!(s.imports.iter().any(|im| im.fqn == "App\\Route" && im.alias == "R"));
        assert!(s.imports.iter().any(|im| im.fqn == "App\\A" && im.alias == "A"));
        assert!(s.imports.iter().any(|im| im.fqn == "App\\B" && im.alias == "C"));
    }

    #[test]
    fn finds_annotation_classes() {
        let text = "<?php\n/**\n * @Annotation\n */\nclass Route {}\n\n#[Attribute]\nclass Get {}\n\nclass Plain {}\n";
        let s = scan(text);
        assert_eq!(s.classes.len(), 3);
        let route = s.classes.iter().find(|c| c.name == "Route").unwrap();
        assert!(route.is_annotation, "docblock @Annotation 应识别为注解");
        let get = s.classes.iter().find(|c| c.name == "Get").unwrap();
        assert!(get.is_annotation, "#[Attribute] 应识别为注解");
        let plain = s.classes.iter().find(|c| c.name == "Plain").unwrap();
        assert!(!plain.is_annotation);
    }

    #[test]
    fn skips_strings_and_line_comments() {
        let text = "<?php\n// class Fake {}\n$a = \"class AlsoFake {}\";\nclass Real {}\n";
        let s = scan(text);
        assert_eq!(s.classes.len(), 1);
        assert_eq!(s.classes[0].name, "Real");
    }

    #[test]
    fn extracts_doc_tags_skipping_standard() {
        let text = "<?php\n/**\n * @Route(\"/x\")\n * @param string $a\n * @return void\n */\nfunction f() {}\n";
        let s = scan(text);
        assert_eq!(s.docblocks.len(), 1);
        let (start, end) = s.docblocks[0];
        let tags = doc_tags(text, start, end);
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].name, "Route");
    }

    #[test]
    fn resolves_short_name_via_import() {
        let text = "<?php\nnamespace App;\nuse Vendor\\Pkg\\Route;\nclass F {}\n";
        let s = scan(text);
        assert_eq!(resolve("Route", &s).as_deref(), Some("Vendor\\Pkg\\Route"));
        assert_eq!(resolve("Other", &s).as_deref(), Some("App\\Other"));
        assert_eq!(resolve("\\Vendor\\Pkg\\Route", &s).as_deref(), Some("Vendor\\Pkg\\Route"));
        // 前导 `\` 是全局限定名：不按命名空间补全、不查导入别名
        assert_eq!(resolve("\\Route", &s).as_deref(), Some("Route"));
        assert_eq!(resolve("\\Other", &s).as_deref(), Some("Other"));
    }

    #[test]
    fn plans_import_with_alias_on_collision() {
        let text = "<?php\nnamespace App;\nuse Other\\Route;\nclass F {}\n";
        let s = scan(text);
        let plan = plan_import(&s, "Vendor\\Pkg\\Route");
        assert_eq!(plan.insert_text, "Route2");
        assert_eq!(plan.statement.as_deref(), Some("use Vendor\\Pkg\\Route as Route2;"));
    }

    #[test]
    fn tag_prefix_finds_typed_text() {
        let text = "<?php\n/**\n * @Rou\n */\nfunction f() {}\n";
        let cursor = text.find("Rou").unwrap() + 3;
        let scanned = scan(text);
        let (at, typed) = tag_prefix(&scanned, text, cursor).unwrap();
        assert_eq!(typed, "Rou");
        assert_eq!(at, cursor - 3);
    }

    #[test]
    fn parses_doc_args() {
        let text = "<?php\n/**\n * @Route(\"/x\", name=\"a\")\n */\nfunction f() {}\n";
        let s = scan(text);
        let (start, end) = s.docblocks[0];
        let tag = doc_tags(text, start, end).remove(0);
        let args = {
            let mut out = Vec::new();
            for i in 0..text.len() {
                if let Some(arg) = arg_at(text, &tag, i)
                    && !out.iter().any(|a: &DocArg| a.start == arg.start)
                {
                    out.push(arg);
                }
            }
            out
        };
        assert_eq!(args.len(), 2);
        assert_eq!(args[0].value, "\"/x\"");
        assert_eq!(args[1].key.as_deref(), Some("name"));
    }

    /// 对抗性边界：use 语句的各种合法/半合法形态。
    #[test]
    fn edge_multi_import_records_every_name() {
        // PHP 允许 use A\B, C\D; 一条语句多个导入
        let text = "<?php\nnamespace App;\nuse Vendor\\Pkg\\Route, Other\\Pkg\\Get;\nclass F {}\n";
        let s = scan(text);
        assert!(
            s.imports.iter().any(|im| im.fqn == "Vendor\\Pkg\\Route"),
            "第一个名字应入表：{:?}",
            s.imports
        );
        assert!(
            s.imports.iter().any(|im| im.fqn == "Other\\Pkg\\Get"),
            "第二个名字也应入表：{:?}",
            s.imports
        );
    }

    #[test]
    fn edge_use_function_const_do_not_pollute_class_imports() {
        // use function / use const 是命名空间级导入（应推进插入点），但不是类导入
        let text = "<?php\nuse function Vendor\\helper;\nuse const Vendor\\FLAG;\nuse Vendor\\Pkg\\Route;\nclass F {}\n";
        let s = scan(text);
        assert!(
            !s.imports.iter().any(|im| im.fqn == "function" || im.fqn == "const"),
            "use function/const 不应以关键字为名入表：{:?}",
            s.imports
        );
        assert!(
            s.imports.iter().any(|im| im.fqn == "Vendor\\Pkg\\Route"),
            "真正的类导入仍应入表"
        );
    }

    #[test]
    fn edge_method_named_use_is_not_import() {
        // PHP 7+ 保留字可作方法名：$obj->use() / Foo::use 不是导入
        let text = "<?php\nnamespace App;\nuse Vendor\\Pkg\\Route;\n$x->use(1);\nFoo::use(2);\nclass F {}\n";
        let s = scan(text);
        assert!(
            !s.imports.iter().any(|im| im.alias == "use" || im.fqn == "use"),
            "->use()/::use() 不应进导入表：{:?}",
            s.imports
        );
        assert_eq!(s.imports.len(), 1, "应只有那条真正的 use：{:?}", s.imports);
    }

    #[test]
    fn edge_group_use_records_all_members() {
        let text = "<?php\nnamespace App;\nuse Vendor\\Pkg\\{Route, Get as Getter};\nclass F {}\n";
        let s = scan(text);
        assert!(s.imports.iter().any(|im| im.fqn == "Vendor\\Pkg\\Route"), "{:?}", s.imports);
        assert!(s.imports.iter().any(|im| im.fqn == "Vendor\\Pkg\\Get" && im.alias == "Getter"), "{:?}", s.imports);
    }

    #[test]
    fn edge_leading_backslash_import_is_recognized() {
        // use \Vendor\Pkg\Route; 与 use Vendor\Pkg\Route; 等价，不得重复导入
        let text = "<?php\nnamespace App;\nuse \\Vendor\\Pkg\\Route;\nclass F {}\n";
        let s = scan(text);
        assert!(
            s.imports.iter().any(|im| im.fqn.trim_start_matches('\\').eq_ignore_ascii_case("Vendor\\Pkg\\Route")
                || im.alias.eq_ignore_ascii_case("Route")),
            "前导反斜杠导入应可识别：{:?}",
            s.imports
        );
        // needs_import 不应要求再导一次
        assert!(
            !crate::support::annotation::needs_import(&s, "Route", "Vendor\\Pkg\\Route"),
            "已导入（前导反斜杠）不应要求重复导入"
        );
    }

    #[test]
    fn edge_import_alias_collision_with_keyword_like_names() {
        // use function 之后不应残留 "function" 别名占用
        let text = "<?php\nuse function Vendor\\helper;\nuse Vendor\\Pkg\\function;\nclass F {}\n";
        let s = scan(text);
        assert!(
            !s.imports.iter().any(|im| im.fqn == "function"),
            "use function 关键字不应以 'function' 为名入表：{:?}",
            s.imports
        );
        // 名为 function 的类导入是合法的，应保留
        assert!(
            s.imports.iter().any(|im| im.fqn == "Vendor\\Pkg\\function"),
            "类 Vendor\\Pkg\\function 应正常入表：{:?}",
            s.imports
        );
    }

    #[test]
    fn edge_anonymous_class_trait_use_not_anchor() {
        let text = "<?php\nnamespace App;\nuse Vendor\\Pkg\\Route;\n$o = new class { use SomeTrait; };\nclass F {}\n";
        let s = scan(text);
        assert!(!s.imports.iter().any(|im| im.fqn.contains("SomeTrait")), "{:?}", s.imports);
    }

    #[test]
    fn edge_cursor_in_docblock_detection() {
        let text = "<?php\n/** @Route */\nclass Demo {}\n";
        assert!(cursor_in_docblock(text, text.find("@Route").unwrap()));
        assert!(!cursor_in_docblock(text, text.find("class").unwrap()));
        assert!(!cursor_in_docblock("<?php\n$x = 1;\n", 7));
    }

    #[test]
    fn edge_cursor_in_docblock_after_close() {
        let text = "<?php\n/** doc */\n$x = each(1);\n";
        assert!(!cursor_in_docblock(text, text.find("each").unwrap()));
    }

    #[test]
    fn summary_takes_first_paragraph() {
        assert_eq!(summary("/**\n * 第一段\n * 第二行\n *\n * @param x\n */"), "第一段 第二行");
    }
}
