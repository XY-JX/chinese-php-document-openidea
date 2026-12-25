#![allow(clippy::indexing_slicing)] // 手写字节游标：越界由有界循环与 get() 排除（豁免政策见 lib.rs）
//! PHP 声明扫描：关键字驱动 + 修饰符任意顺序 + 容器归属。
//!
//! `extract_one_symbol`（同文件按需抽取）与 `extract_from_file`（PSR-4 定向读文件）
//! 共用这一套语义——PHP 声明形式多且杂（`define()` 常量、枚举 case、类型常量、
//! 任意顺序修饰符、抽象方法无体……），分散在两处各写一份必然各漏一种。
//!
//! 流程：先把注释与字符串**掩码**成空格（偏移不变、引号保留），结构扫描全部
//! 在掩码文本上进行——字符串里的 `"class Foo"`、注释里的 `// const X`、
//! heredoc 中的示例代码天然不构成假声明；`define('NAME', …)` 的名字再从
//! 原文同偏移处取回。

/// 声明种类。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeclKind {
    Function,
    /// `const NAME = …`（全局/命名空间/类/接口/trait/enum 常量）。
    Const,
    /// `define('NAME', …)` 调用定义的常量。
    Define,
    /// class / interface / trait / enum 声明。
    ClassLike,
    /// 枚举 case 项（PHP 8.1+）。
    EnumCase,
    /// 属性 / 参数声明：`[修饰符…][类型] $name`。
    Property,
}

/// 命中的一处声明：名字的字节区间 + 种类 + 所属容器（类/枚举短名）。
pub struct DeclMatch {
    pub ns: usize,
    pub ne: usize,
    pub kind: DeclKind,
    pub container: Option<String>,
}

/// 声明修饰符（任意顺序组合）。
const MODIFIERS: &[&str] =
    &["public", "protected", "private", "static", "abstract", "final", "readonly", "var"];

/// `$name` 前紧邻该词时不算属性/参数声明的语句关键字（`return $x`、`echo $x` 是使用）。
const NON_DECL_WORDS: &[&str] = &[
    "return", "echo", "print", "throw", "yield", "case", "new", "instanceof", "as", "and", "or", "xor",
    "clone", "include", "include_once", "require", "require_once", "isset", "unset", "empty", "list",
    "array", "exit", "die", "if", "else", "elseif", "while", "for", "foreach", "switch", "match", "do",
    "try", "catch", "finally", "declare", "global", "use", "namespace", "default", "break", "continue",
    "fn", "function", "print_r",
];

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 128
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 128
}

/// 类型词字节：标识符 + 命名分隔符 `\` + 联合/交叉/可空 `|` `&` `?`。
fn is_type_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 128 || matches!(b, b'\\' | b'|' | b'&' | b'?')
}

/// 把注释与字符串掩成空格：引号保留、字节偏移不变、UTF-8 安全
/// （只覆写 ASCII 字节，多字节字符的续字节 ≥0x80 永不触碰）、
/// **换行符原样保留**——掩码文本与原文的行结构完全一致，逐行处理才对得上行号。
///
/// 掩码后：`#[Attribute]` 的 `#` 分支被排除（不是注释）；heredoc/nowdoc
/// 整体掩掉（示例代码不产生假声明）；`<?php` / `<?=` / `<?` 开标签掩掉
/// （否则 `<?php\nfunction f()` 的 "php" 会被当作声明前的普通词）；
/// 含开标签的文件里，标签之间的行内 HTML 段也整体掩掉。无开标签的文本
/// 按纯 PHP 片段处理（模板片段与测试片段都常见）。
pub fn mask_comments_and_strings(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = bytes.to_vec();
    let has_open_tag = contains_open_tag(text);
    let mut in_php = !has_open_tag;
    let mut i = 0usize;
    while i < bytes.len() {
        if !in_php {
            // HTML 段：全部掩掉，直到下一个开标签。
            if bytes[i] == b'<' && bytes.get(i + 1) == Some(&b'?') {
                let tag_len = open_tag_len(text, i);
                mask_range(&mut out, i, i + tag_len);
                i += tag_len;
                in_php = true;
            } else {
                mask_byte(&mut out, i);
                i += 1;
            }
            continue;
        }
        // 闭标签 `?>`：保留原样（`>` 是声明边界），转入 HTML 段。
        if bytes[i] == b'?' && bytes.get(i + 1) == Some(&b'>') {
            i += 2;
            in_php = false;
            continue;
        }
        match bytes[i] {
            b'\'' | b'"' | b'`' => {
                // 字符串：内容掩掉，引号保留（define('NAME') 的名字要从原文同偏移取回）。
                let quote = bytes[i];
                let mut j = i + 1;
                while j < bytes.len() {
                    if bytes[j] == b'\\' {
                        j += 2;
                        continue;
                    }
                    if bytes[j] == quote {
                        break;
                    }
                    j += 1;
                }
                let end = j.min(bytes.len());
                mask_range(&mut out, i + 1, end);
                i = if j < bytes.len() { j + 1 } else { bytes.len() };
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                // 行注释在 `?>` 处终止（PHP 语义：`// x ?>HTML` 的 HTML 会输出）。
                while i < bytes.len() && bytes[i] != b'\n' {
                    if bytes[i] == b'?' && bytes.get(i + 1) == Some(&b'>') {
                        break;
                    }
                    mask_byte(&mut out, i);
                    i += 1;
                }
            }
            b'#' if bytes.get(i + 1) != Some(&b'[') => {
                // `#` 行注释（`#[` 是属性，留给代码结构；属性内字符串已掩掉）。
                // 与 `//` 相同：`?>` 处终止。
                while i < bytes.len() && bytes[i] != b'\n' {
                    if bytes[i] == b'?' && bytes.get(i + 1) == Some(&b'>') {
                        break;
                    }
                    mask_byte(&mut out, i);
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                mask_byte(&mut out, i);
                mask_byte(&mut out, i + 1);
                let mut j = i + 2;
                while j + 1 < bytes.len() && !(bytes[j] == b'*' && bytes[j + 1] == b'/') {
                    mask_byte(&mut out, j);
                    j += 1;
                }
                if j + 1 < bytes.len() {
                    mask_byte(&mut out, j);
                    mask_byte(&mut out, j + 1);
                    i = j + 2;
                } else {
                    mask_range(&mut out, j, bytes.len());
                    i = bytes.len();
                }
            }
            b'<' if bytes.get(i + 1) == Some(&b'<') && bytes.get(i + 2) == Some(&b'<') => {
                i = mask_heredoc(text, &mut out, i);
            }
            b'<' if bytes.get(i + 1) == Some(&b'?') => {
                // PHP 段内直接出现开标签（`?>…<?php` 已被上面处理；这里兜 `<?=` 等）。
                let tag_len = open_tag_len(text, i);
                mask_range(&mut out, i, i + tag_len);
                i += tag_len;
            }
            _ => i += 1,
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

/// 掩一个字节为空格——但换行符原样保留（掩码文本与原文行结构必须一致）。
fn mask_byte(out: &mut [u8], at: usize) {
    if out[at] != b'\n' && out[at] != b'\r' {
        out[at] = b' ';
    }
}

fn mask_range(out: &mut [u8], start: usize, end: usize) {
    for slot in out.iter_mut().take(end).skip(start) {
        if *slot != b'\n' && *slot != b'\r' {
            *slot = b' ';
        }
    }
}

/// 文本里是否有 PHP 开标签（`<?php` 大小写不敏感 / `<?=` / `<?`）。
fn contains_open_tag(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'<' && bytes[i + 1] == b'?' {
            return true;
        }
        i += 1;
    }
    false
}

/// `<?` 开标签的长度：`<?php`（后随非标识符字符）5、`<?=` 3、其余 `<?` 2。
/// 切片一律走 `get()`——`<?a中` 这类文本在裸切片下会劈开多字节字符 panic。
fn open_tag_len(text: &str, at: usize) -> usize {
    let rest = &text[at..];
    if rest.len() >= 5
        && rest.get(..5).is_some_and(|h| h.eq_ignore_ascii_case("<?php"))
        && !text.as_bytes().get(at + 5).copied().is_some_and(is_ident_byte)
    {
        5
    } else if rest.len() >= 3 && rest.get(..3) == Some("<?=") {
        3
    } else {
        2
    }
}

/// heredoc/nowdoc：`<<<LABEL` … 单独一行 `LABEL`（可带 `;`/`)` 等后续符号，
/// PHP 7.3+ 灵活语法允许缩进与尾随代码）。结束标签本身掩掉，但 `;`/`)`
/// 等保留——它们是声明边界，掩掉会让 heredoc 之后的声明失去上下文。
/// 找不到结束标签时掩到文末（未闭合的 heredoc 本来就是 PHP 语法错误）。
fn mask_heredoc(text: &str, out: &mut [u8], start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut j = start + 3;
    while j < bytes.len() && bytes[j] != b'\n' && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    let quoted = matches!(bytes.get(j), Some(b'\'') | Some(b'"'));
    let label_start = if quoted { j + 1 } else { j };
    let mut k = label_start;
    while k < bytes.len() && (bytes[k].is_ascii_alphanumeric() || bytes[k] == b'_') {
        k += 1;
    }
    let label = &bytes[label_start..k];
    if label.is_empty() {
        return start + 3;
    }
    // 找结束行：行内（允许缩进）以 LABEL 开头、后随非标识符字符。
    let mut line_start = text[k..].find('\n').map(|p| k + p + 1).unwrap_or(bytes.len());
    let mut end = bytes.len();
    while line_start < bytes.len() {
        let line_end = text[line_start..].find('\n').map(|p| line_start + p).unwrap_or(bytes.len());
        let line = &text[line_start..line_end];
        let content = line.trim();
        if content.as_bytes().starts_with(label) {
            let after = content[label.len()..].chars().next();
            if after.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c >= '\u{80}')) {
                // 掩到标签末尾：标签后的 `;`/`)` 等保留作边界。
                end = line_start + (line.len() - line.trim_start().len()) + label.len();
                break;
            }
        }
        line_start = line_end + 1;
    }
    mask_range(out, start, end.min(bytes.len()));
    end.min(bytes.len())
}

/// 声明关键字之前必须是「声明上下文」：只允许修饰符词（public/static/…）连续出现，
/// 最终落在边界字符上——文件开头、`;` `{` `}` `>`（闭标签）`]`（属性）`:` `(`（形参表）
/// `,`（形参表逗号分隔的第二个参数起）。
/// 由此排除 `use function`、`use const`、`new class`、`return function`、
/// `use ($x)` 之后、字符串里的 "class Foo" 等假声明。
/// 注释已掩码，无需再考虑 `/** */` 与 `//` 前缀。
fn decl_context_before(masked: &str, at: usize) -> bool {
    let bytes = masked.as_bytes();
    let mut i = at;
    let mut steps = 0;
    while steps < 8 {
        steps += 1;
        while i > 0 && bytes[i - 1].is_ascii_whitespace() {
            i -= 1;
        }
        if i == 0 {
            return true;
        }
        let b = bytes[i - 1];
        if matches!(b, b';' | b'{' | b'}' | b'>' | b']' | b':' | b'(' | b',') {
            return true;
        }
        if b.is_ascii_alphanumeric() || b == b'_' {
            let end = i;
            let mut s = i;
            while s > 0 && (bytes[s - 1].is_ascii_alphanumeric() || bytes[s - 1] == b'_') {
                s -= 1;
            }
            let word = &masked[s..end];
            if MODIFIERS.iter().any(|m| word.eq_ignore_ascii_case(m)) {
                i = s;
                continue;
            }
            return false;
        }
        return false;
    }
    false
}

/// 从 `from` 起找下一个整词声明关键字（大小写不敏感），返回 (起点, 关键字)。
fn next_keyword(masked: &str, from: usize) -> Option<(usize, &'static str)> {
    let bytes = masked.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        let kw: Option<&'static str> = match bytes[i].to_ascii_lowercase() {
            b'f' => starts_kw(masked, i, "function"),
            b'c' => starts_kw(masked, i, "const")
                .or_else(|| starts_kw(masked, i, "class"))
                .or_else(|| starts_kw(masked, i, "case")),
            b'i' => starts_kw(masked, i, "interface"),
            b't' => starts_kw(masked, i, "trait"),
            b'e' => starts_kw(masked, i, "enum"),
            b'd' => starts_kw(masked, i, "define"),
            _ => None,
        };
        if let Some(kw) = kw {
            let before_ok = i == 0 || !is_word_byte(bytes[i - 1]);
            let after = i + kw.len();
            let after_ok = bytes.get(after).is_none_or(|b| !is_word_byte(*b));
            if before_ok && after_ok {
                return Some((i, kw));
            }
        }
        i += 1;
    }
    None
}

fn starts_kw(masked: &str, at: usize, kw: &'static str) -> Option<&'static str> {
    masked
        .get(at..at + kw.len())
        .filter(|head| head.eq_ignore_ascii_case(kw))
        .map(|_| kw)
}

/// 在文本中找 `name` 的声明。语义按 PHP 名字规则：函数/类名大小写不敏感，
/// 常量（const/define/枚举 case）与属性名大小写敏感。
pub fn find_declaration(text: &str, name: &str) -> Option<DeclMatch> {
    if name.is_empty() || name.len() > 256 || name.contains('$') {
        return None;
    }
    let masked = mask_comments_and_strings(text);
    find_declaration_masked(&masked, text, name)
}

/// 同 [`find_declaration`]，但掩码文本由调用方提供——同一文本要在一次请求里
/// 查多个符号时（悬停/行内/签名的常见形态），全文掩码只应算一遍。
/// `masked` 必须是 `mask_comments_and_strings(text)` 的结果（同偏移、同行结构）。
pub fn find_declaration_masked(masked: &str, text: &str, name: &str) -> Option<DeclMatch> {
    if name.is_empty() || name.len() > 256 || name.contains('$') {
        return None;
    }
    let mut from = 0usize;
    while let Some((kw_at, kw)) = next_keyword(masked, from) {
        from = kw_at + kw.len();
        let hit = match kw {
            "define" => match_define(masked, text, kw_at, name),
            "case" => match_enum_case(masked, text, kw_at, name),
            "const" => match_const(masked, text, kw_at, name),
            "function" => match_function(masked, text, kw_at, name),
            _ => match_class_like(masked, text, kw_at, kw, name),
        };
        if hit.is_some() {
            return hit;
        }
    }
    match_property(masked, name)
}

fn match_function(masked: &str, text: &str, kw_at: usize, name: &str) -> Option<DeclMatch> {
    if !decl_context_before(masked, kw_at) {
        return None;
    }
    let bytes = masked.as_bytes();
    let mut j = kw_at + "function".len();
    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    if bytes.get(j) == Some(&b'&') {
        j += 1;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
    }
    let ns = j;
    while j < bytes.len() && is_ident_byte(bytes[j]) {
        j += 1;
    }
    if j == ns {
        return None;
    }
    let cand = text.get(ns..j)?;
    if !cand.eq_ignore_ascii_case(name) {
        return None;
    }
    let mut k = j;
    while k < bytes.len() && bytes[k].is_ascii_whitespace() {
        k += 1;
    }
    // 函数声明：名字后必须 `(`——排除 `use function foo;` 等。
    if bytes.get(k) != Some(&b'(') {
        return None;
    }
    Some(DeclMatch {
        ns,
        ne: j,
        kind: DeclKind::Function,
        container: enclosing_container(masked, kw_at),
    })
}

fn match_class_like(
    masked: &str,
    text: &str,
    kw_at: usize,
    kw: &str,
    name: &str,
) -> Option<DeclMatch> {
    if !decl_context_before(masked, kw_at) {
        return None;
    }
    let bytes = masked.as_bytes();
    let mut j = kw_at + kw.len();
    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    let ns = j;
    while j < bytes.len() && is_ident_byte(bytes[j]) {
        j += 1;
    }
    if j == ns {
        return None;
    }
    let cand = text.get(ns..j)?;
    // 类名/接口名大小写不敏感（PHP 语义）。
    if !cand.eq_ignore_ascii_case(name) {
        return None;
    }
    // 名字后：空白（extends/implements 前）、`{`、枚举 backing 的 `:`。
    let next = bytes.get(j).copied().unwrap_or(0);
    if !(next.is_ascii_whitespace() || next == b'{' || next == b':') {
        return None;
    }
    Some(DeclMatch {
        ns,
        ne: j,
        kind: DeclKind::ClassLike,
        container: None,
    })
}

fn match_const(masked: &str, text: &str, kw_at: usize, name: &str) -> Option<DeclMatch> {
    if !decl_context_before(masked, kw_at) {
        return None;
    }
    let bytes = masked.as_bytes();
    let mut j = kw_at + "const".len();
    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    // 第一词（可能含 `\ | & ?`——类型常量的类型部分）。
    let w1_start = j;
    while j < bytes.len() && is_type_word_byte(bytes[j]) {
        j += 1;
    }
    let w1_end = j;
    let mut ns = w1_start;
    let mut ne = w1_end;
    // PHP 8.3 类型常量 `const int NAME = 1`：两词 + `=` 时第一词是类型。
    // 无关键字白名单——`const Foo BAR = 1`（类类型）与 `const int MAX = 1` 同一规则判定。
    if j > w1_start && bytes.get(j).is_some_and(|b| b.is_ascii_whitespace()) {
        let mut k = j;
        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
            k += 1;
        }
        let w2_start = k;
        while k < bytes.len() && is_ident_byte(bytes[k]) {
            k += 1;
        }
        if k > w2_start {
            let mut m = k;
            while m < bytes.len() && bytes[m].is_ascii_whitespace() {
                m += 1;
            }
            if matches!(bytes.get(m).copied(), Some(b'=') | Some(b';') | Some(b',')) {
                ns = w2_start;
                ne = k;
            }
        }
    }
    // 常量名大小写敏感（PHP 8 起 define() 亦不区分大小写已移除）。
    if ns < ne && text.get(ns..ne) == Some(name) {
        let next = bytes.get(ne).copied().unwrap_or(0);
        if matches!(next, b'=' | b';' | b',') || next.is_ascii_whitespace() {
            return Some(DeclMatch {
                ns,
                ne,
                kind: DeclKind::Const,
                container: enclosing_container(masked, kw_at),
            });
        }
    }
    // 多常量声明：`const A = 1, B = 2;` —— 逗号后的名字。
    let stmt_end = masked[kw_at..]
        .find(';')
        .map(|p| kw_at + p)
        .unwrap_or_else(|| masked.len().min(kw_at + 4096));
    let mut k = ne.max(w1_end);
    while k < stmt_end {
        let Some(comma) = masked[k..stmt_end].find(',') else {
            break;
        };
        let mut m = k + comma + 1;
        while m < stmt_end && bytes[m].is_ascii_whitespace() {
            m += 1;
        }
        let ns2 = m;
        while m < stmt_end && is_ident_byte(bytes[m]) {
            m += 1;
        }
        if m > ns2 && text.get(ns2..m) == Some(name) {
            return Some(DeclMatch {
                ns: ns2,
                ne: m,
                kind: DeclKind::Const,
                container: enclosing_container(masked, kw_at),
            });
        }
        k = m.max(k + comma + 1);
    }
    None
}

fn match_define(masked: &str, text: &str, kw_at: usize, name: &str) -> Option<DeclMatch> {
    // define() 是函数调用而非声明，不做修饰符上下文校验；但排除 `->define(`/`::define(`。
    let before = masked[..kw_at].trim_end();
    if before.ends_with("->") || before.ends_with("::") {
        return None;
    }
    let bytes = masked.as_bytes();
    let mut j = kw_at + "define".len();
    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    if bytes.get(j) != Some(&b'(') {
        return None;
    }
    j += 1;
    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    // 引号里的名字在掩码文本中已被掩掉，从原文同偏移取回。
    let quote = *bytes.get(j)?;
    if quote != b'\'' && quote != b'"' {
        return None;
    }
    let ns = j + 1;
    let rest = text.get(ns..)?;
    let q_end = rest.find(quote as char)?;
    let ne = ns + q_end;
    if text.get(ns..ne) != Some(name) {
        return None;
    }
    // 第一个参数之后必须还有 `,`（define 至少两个实参）。
    let mut k = ne + 1;
    while k < bytes.len() && bytes[k].is_ascii_whitespace() {
        k += 1;
    }
    if bytes.get(k) != Some(&b',') {
        return None;
    }
    Some(DeclMatch {
        ns,
        ne,
        kind: DeclKind::Define,
        container: None,
    })
}

fn match_enum_case(masked: &str, text: &str, kw_at: usize, name: &str) -> Option<DeclMatch> {
    if !decl_context_before(masked, kw_at) {
        return None;
    }
    let bytes = masked.as_bytes();
    let mut j = kw_at + "case".len();
    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    let ns = j;
    while j < bytes.len() && is_ident_byte(bytes[j]) {
        j += 1;
    }
    if j == ns {
        return None;
    }
    // 枚举 case 名大小写敏感。
    if text.get(ns..j) != Some(name) {
        return None;
    }
    // 名字后必须 `=` / `;` / `,`——switch 的 `case LABEL:` 由此天然排除。
    let mut k = j;
    while k < bytes.len() && bytes[k].is_ascii_whitespace() {
        k += 1;
    }
    let next = bytes.get(k).copied()?;
    if !matches!(next, b'=' | b';' | b',') {
        return None;
    }
    // switch 里 `case LABEL;` 也合法 PHP——必须在 enum 块内才算枚举 case。
    let enum_name = enclosing_enum_name(masked, kw_at)?;
    Some(DeclMatch {
        ns,
        ne: j,
        kind: DeclKind::EnumCase,
        container: Some(enum_name),
    })
}

/// 属性 / 参数声明：`[修饰符…][类型] $name` 后随 `;` `=` `{` `,` `)`；
/// 无类型形参 `f($x)`、`f($a, $x)` 与局部赋值 `$x = …` 也算定义位。
/// 排除 `return $x`、`echo $x`、`$x == 1`、`foo($x)` 等使用位。
fn match_property(masked: &str, name: &str) -> Option<DeclMatch> {
    let dollar = format!("${name}");
    let bytes = masked.as_bytes();
    let mut from = 0usize;
    while let Some(pos) = masked[from..].find(&dollar) {
        let at = from + pos;
        from = at + dollar.len();
        let after = at + dollar.len();
        // `$nameX` 不算命中 `$name`。
        if bytes.get(after).is_some_and(|b| is_ident_byte(*b)) {
            continue;
        }
        // `$` 前：跳过空白与传引用标记 `&`（`f(&$item)` 的 `&` 不是类型的一部分），
        // 再看是哪种定义位。
        let mut i = at;
        while i > 0 && bytes[i - 1].is_ascii_whitespace() {
            i -= 1;
        }
        if i > 0 && bytes[i - 1] == b'&' {
            i -= 1;
            while i > 0 && bytes[i - 1].is_ascii_whitespace() {
                i -= 1;
            }
        }
        if i == 0 {
            // 文首（`<?php` 被掩码后常见）：语句开头的裸赋值 `$x = …`。
            let mut k = after;
            while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                k += 1;
            }
            if bytes.get(k) == Some(&b'=')
                && !matches!(bytes.get(k + 1).copied(), Some(b'=') | Some(b'>'))
            {
                return Some(DeclMatch {
                    ns: at,
                    ne: after,
                    kind: DeclKind::Property,
                    container: None,
                });
            }
            continue;
        }
        let end = i;
        let mut s = i;
        while s > 0 && is_type_word_byte(bytes[s - 1]) {
            s -= 1;
        }
        let has_prefix_word = s < end;
        let mut decl_at = s;
        if has_prefix_word {
            // 修饰符或类型词：`protected string $token`。
            let word = &masked[s..end];
            let lowered = word.to_ascii_lowercase();
            let is_mod = MODIFIERS.iter().any(|m| lowered == *m);
            let is_type = word
                .chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '\\' || c == '?')
                && !NON_DECL_WORDS.contains(&lowered.as_str());
            if !(is_mod || is_type) {
                continue;
            }
        } else {
            // 无前缀词：只可能是「形参位」或「语句开头的局部赋值」。
            let prev = bytes[i - 1];
            if prev == b'(' || prev == b',' {
                // 形参表内：`function f($x)` / `f($a, $x)`——向上找括号，必须是 function/fn 的形参表。
                if !is_callable_param_position(masked, at) {
                    continue;
                }
                decl_at = i;
            } else {
                // 语句边界后的裸赋值 `$x = …`（`==` / `=>` 不算）。
                // `case X: $x = 1;` 的单冒号可以；`Foo::$x` 的双冒号是静态访问，不算。
                let boundary = match prev {
                    b';' | b'{' | b'}' | b'>' | b')' => true,
                    b':' => !(i >= 2 && bytes[i - 2] == b':'),
                    _ => false,
                };
                if !boundary {
                    continue;
                }
                decl_at = i;
            }
        }
        if !decl_context_before(masked, decl_at) {
            continue;
        }
        // `$name` 之后：`;` `=` `{` `,` `)` 才是声明（PHP 8.4 属性钩子是 `{`）。
        let mut k = after;
        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
            k += 1;
        }
        let next = bytes.get(k).copied().unwrap_or(0);
        let next_next = bytes.get(k + 1).copied().unwrap_or(0);
        let valid_next = match next {
            b';' | b'{' | b',' | b')' => true,
            // `=` 可以，`==`（比较）与 `=>`（箭头/键值）不行。
            b'=' => next_next != b'=' && next_next != b'>',
            _ => false,
        };
        if !valid_next {
            continue;
        }
        return Some(DeclMatch {
            ns: at,
            ne: after,
            kind: DeclKind::Property,
            container: enclosing_container(masked, decl_at),
        });
    }
    None
}

/// `$` 是否处在 `function`/`fn` 的形参表里：从 `$` 向前做有界括号回走，
/// 找到直接包住它的 `(`，该 `(` 之前必须是 function/fn 声明（可带名字、可带 `&`）。
/// `foo($x)`、`if ($x)`、`new Foo($x)` 的括号前是调用/控制词，不算。
fn is_callable_param_position(masked: &str, dollar_at: usize) -> bool {
    let bytes = masked.as_bytes();
    let floor = dollar_at.saturating_sub(8 * 1024);
    let mut depth = 0i32;
    let mut i = dollar_at;
    let mut open_paren = None;
    while i > floor {
        i -= 1;
        match bytes[i] {
            b')' => depth += 1,
            b'(' => {
                if depth == 0 {
                    open_paren = Some(i);
                    break;
                }
                depth -= 1;
            }
            // 语句边界：不在形参表里（例如 `foo(); $x` 的孤立括号）。
            b';' | b'{' | b'}' => return false,
            _ => {}
        }
    }
    let Some(op) = open_paren else { return false };
    // 紧邻 `(` 的词：是 `function`/`fn` 本身（匿名函数、箭头函数）直接算形参表；
    // 否则它是函数名，再前一词必须是 `function`（命名函数 `function f($x)`）。
    // 注意不能先跳过紧邻括号的词——`fn($x)` 的 "fn" 会被当函数名吞掉。
    let mut j = op;
    while j > 0 && bytes[j - 1].is_ascii_whitespace() {
        j -= 1;
    }
    let read_word_back = |from: usize| -> (usize, usize) {
        let mut s = from;
        while s > 0 && is_ident_byte(bytes[s - 1]) {
            s -= 1;
        }
        (s, from)
    };
    let (s1, e1) = read_word_back(j);
    if s1 < e1 {
        let w1 = &masked[s1..e1];
        if w1.eq_ignore_ascii_case("function") || w1.eq_ignore_ascii_case("fn") {
            return true;
        }
        let mut j2 = s1;
        while j2 > 0 && bytes[j2 - 1].is_ascii_whitespace() {
            j2 -= 1;
        }
        // 引用返回 `function &f($x)`：名字前还有 `&`。
        if j2 > 0 && bytes[j2 - 1] == b'&' {
            j2 -= 1;
            while j2 > 0 && bytes[j2 - 1].is_ascii_whitespace() {
                j2 -= 1;
            }
        }
        let (s2, e2) = read_word_back(j2);
        if s2 < e2 {
            let w2 = &masked[s2..e2];
            return w2.eq_ignore_ascii_case("function");
        }
    }
    false
}

/// 从 `at` 向前做有界花括号回走（64KB），找到直接包住它的块，再读块头——
/// `class X` / `interface X` / `trait X` / `enum X: string` 的声明名。
/// 顶层函数、if 块里的条件定义、匿名类都返回 `None`。
fn enclosing_container(masked: &str, at: usize) -> Option<String> {
    let (kind, name) = enclosing_block_header(masked, at)?;
    match kind {
        "class" | "interface" | "trait" | "enum" => Some(name),
        _ => None,
    }
}

fn enclosing_enum_name(masked: &str, at: usize) -> Option<String> {
    let (kind, name) = enclosing_block_header(masked, at)?;
    (kind == "enum").then_some(name)
}

/// 返回包住 `at` 的块的 (声明关键字, 名字)。掩码文本上游走，串与注释里的
/// 花括号已被掩成空格，深度计数不受干扰。
fn enclosing_block_header(masked: &str, at: usize) -> Option<(&'static str, String)> {
    let bytes = masked.as_bytes();
    let floor = at.saturating_sub(64 * 1024);
    let mut depth = 0i32;
    let mut i = at;
    let mut block_start = None;
    while i > floor {
        i -= 1;
        match bytes[i] {
            b'}' => depth += 1,
            b'{' => {
                if depth == 0 {
                    block_start = Some(i);
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    let bs = block_start?;
    // 块头允许的字符：标识符、`\`、枚举 backing 的 `:`、implements 列表的 `,`、空白。
    let mut h = bs;
    while h > 0 {
        let b = bytes[h - 1];
        if is_ident_byte(b) || matches!(b, b'\\' | b':' | b',') || b.is_ascii_whitespace() {
            h -= 1;
        } else {
            break;
        }
    }
    let header = &masked[h..bs];
    for kind in ["class", "interface", "trait", "enum"] {
        let mut search = 0usize;
        while let Some(pos) = header[search..].find(kind) {
            let kw_at = h + search + pos;
            search += pos + kind.len();
            let before_ok = kw_at == 0 || !is_word_byte(bytes[kw_at - 1]);
            let after = kw_at + kind.len();
            let after_ok = bytes.get(after).is_none_or(|b| !is_word_byte(*b));
            if !(before_ok && after_ok) {
                continue;
            }
            let mut k = after;
            while k < bs && bytes[k].is_ascii_whitespace() {
                k += 1;
            }
            // 匿名类 `new class extends Foo`：extends/implements 之后才是名字。
            let mut cand = (k, k);
            let mut skipped_clause = false;
            while k < bs {
                let ws = k;
                while k < bs && is_ident_byte(bytes[k]) {
                    k += 1;
                }
                if k == ws {
                    break;
                }
                let word = &masked[ws..k];
                if !skipped_clause
                    && (word.eq_ignore_ascii_case("extends") || word.eq_ignore_ascii_case("implements"))
                {
                    skipped_clause = true;
                    while k < bs && bytes[k].is_ascii_whitespace() {
                        k += 1;
                    }
                    continue;
                }
                cand = (ws, k);
                break;
            }
            if cand.1 > cand.0
                && let Some(name) = masked.get(cand.0..cand.1)
                && !name.is_empty()
            {
                return Some((kind, name.to_string()));
            }
            // `class` 在块头但没有名字（匿名类）：不认作容器。
            return None;
        }
    }
    None
}

/// 命中的一处顶层符号名：名字区间 + 种类（helpers 文件批量抽取用）。
pub struct NameHit {
    pub ns: usize,
    pub ne: usize,
    pub kind: DeclKind,
}

/// 批量扫描顶层符号名：`function NAME(`、`define('NAME', …)`、`const NAME = …`。
/// 只收**顶层**声明（类/接口/trait/enum 体内的方法与常量由单符号抽取按容器覆盖），
/// 名字文本由调用方从原文同偏移取。composer autoload.files 的 helpers 文件用。
pub fn scan_top_level_names(text: &str) -> Vec<NameHit> {
    let masked = mask_comments_and_strings(text);
    let bytes = masked.as_bytes();
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some((kw_at, kw)) = next_keyword(&masked, from) {
        from = kw_at + kw.len();
        match kw {
            "function" => {
                let Some((ns, ne)) = decl_name_after(&masked, kw_at, "function") else { continue };
                // 名字后必须 `(`
                let mut k = ne;
                while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                    k += 1;
                }
                if bytes.get(k) != Some(&b'(') {
                    continue;
                }
                if enclosing_container(&masked, kw_at).is_some() {
                    continue; // 类内方法不走这里
                }
                out.push(NameHit { ns, ne, kind: DeclKind::Function });
            }
            "define" => {
                let Some((ns, ne)) = define_quoted_name(&masked, text, kw_at) else { continue };
                out.push(NameHit { ns, ne, kind: DeclKind::Define });
            }
            "const" => {
                if !decl_context_before(&masked, kw_at) {
                    continue;
                }
                let Some((ns, ne)) = const_declared_name(&masked, kw_at) else { continue };
                if enclosing_container(&masked, kw_at).is_some() {
                    continue; // 类内常量不走这里
                }
                out.push(NameHit { ns, ne, kind: DeclKind::Const });
            }
            _ => {}
        }
    }
    out
}

/// `kw` 之后跳过空白与可选 `&`，读标识符名字 → (起点, 终点)。
fn decl_name_after(masked: &str, kw_at: usize, kw: &str) -> Option<(usize, usize)> {
    let bytes = masked.as_bytes();
    let mut j = kw_at + kw.len();
    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    if bytes.get(j) == Some(&b'&') {
        j += 1;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
    }
    let ns = j;
    while j < bytes.len() && is_ident_byte(bytes[j]) {
        j += 1;
    }
    (j > ns).then_some((ns, j))
}

/// `define(` 后引号里的名字：结构在掩码文本上定位，名字从原文同偏移取回。
fn define_quoted_name(masked: &str, text: &str, kw_at: usize) -> Option<(usize, usize)> {
    let before = masked[..kw_at].trim_end();
    if before.ends_with("->") || before.ends_with("::") {
        return None;
    }
    let bytes = masked.as_bytes();
    let mut j = kw_at + "define".len();
    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    if bytes.get(j) != Some(&b'(') {
        return None;
    }
    j += 1;
    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    let quote = *bytes.get(j)?;
    if quote != b'\'' && quote != b'"' {
        return None;
    }
    let ns = j + 1;
    let rest = text.get(ns..)?;
    let q_end = rest.find(quote as char)?;
    Some((ns, ns + q_end))
}

/// `const` 声明的名字（跳过 PHP 8.3 类型词；多常量列表的第一个名字）。
fn const_declared_name(masked: &str, kw_at: usize) -> Option<(usize, usize)> {
    let bytes = masked.as_bytes();
    let mut j = kw_at + "const".len();
    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    let w1_start = j;
    while j < bytes.len() && is_type_word_byte(bytes[j]) {
        j += 1;
    }
    let w1_end = j;
    if w1_end == w1_start {
        return None;
    }
    // 两词形式（`const int NAME = 1`）：第一词是类型。
    if bytes.get(j).is_some_and(|b| b.is_ascii_whitespace()) {
        let mut k = j;
        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
            k += 1;
        }
        let w2_start = k;
        while k < bytes.len() && is_ident_byte(bytes[k]) {
            k += 1;
        }
        if k > w2_start {
            let mut m = k;
            while m < bytes.len() && bytes[m].is_ascii_whitespace() {
                m += 1;
            }
            if matches!(bytes.get(m).copied(), Some(b'=') | Some(b';') | Some(b',')) {
                return Some((w2_start, k));
            }
        }
    }
    let mut m = w1_end;
    while m < bytes.len() && bytes[m].is_ascii_whitespace() {
        m += 1;
    }
    if matches!(bytes.get(m).copied(), Some(b'=') | Some(b';') | Some(b',')) {
        Some((w1_start, w1_end))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind_of(text: &str, name: &str) -> Option<(DeclKind, Option<String>)> {
        find_declaration(text, name).map(|d| (d.kind, d.container))
    }

    // ===== 掩码 =====

    #[test]
    fn mask_hides_comments_strings_and_html_sections() {
        let text = "<?php\n// function fake() {}\n$s = \"class Fake\";\n/* const FAKE = 1; */\nfunction real() {}\n?>\n<div>class Html</div>\n<?php\nfunction real2() {}\n";
        let masked = mask_comments_and_strings(text);
        // 注释与字符串内容成空格，真声明仍在
        assert!(masked.contains("function real()"), "{masked}");
        assert!(masked.contains("function real2()"), "{masked}");
        assert!(!masked.contains("fake"), "{masked}");
        assert!(!masked.contains("class Fake"), "{masked}");
        assert!(!masked.contains("FAKE"), "{masked}");
        // 偏移不变
        assert_eq!(masked.len(), text.len());
    }

    #[test]
    fn mask_keeps_define_quotes_and_offsets() {
        let text = "<?php\ndefine('APP_DEBUG', true);\n";
        let masked = mask_comments_and_strings(text);
        assert!(masked.contains("define('"), "{masked}");
        // 引号保留、名字被掩成空格
        assert!(!masked.contains("APP_DEBUG"), "{masked}");
        assert_eq!(masked.len(), text.len());
    }

    #[test]
    fn mask_line_comment_ends_at_close_tag() {
        // PHP 语义：`// x ?>HTML` 的 HTML 会被输出，注释在 ?> 处终止。
        let text = "<?php\n// comment ?>\n<div>class Foo</div>\n";
        let masked = mask_comments_and_strings(text);
        assert!(!masked.contains("class Foo"), "HTML 段的假声明应被掩掉：{masked}");
    }

    #[test]
    fn mask_treats_tagless_text_as_php_fragment() {
        let text = "function f() {} class C {}";
        let masked = mask_comments_and_strings(text);
        assert!(masked.contains("function f()"), "{masked}");
        assert!(masked.contains("class C"), "{masked}");
    }

    #[test]
    fn open_tag_with_multibyte_tail_no_panic() {
        // 对抗：`<?a中`、`<?中` 这类开标签后跟多字节字符——裸切片会劈开字符 panic。
        for text in ["<?a中文 class X", "<?中文 function f() {}", "<?=", "<?", "<?php中文"] {
            let _ = mask_comments_and_strings(text);
            let _ = find_declaration(text, "f");
            let _ = find_declaration(text, "X");
        }
    }

    #[test]
    fn arrow_function_and_reference_return_params_matched() {
        // 箭头函数 `fn($x)` 与引用返回 `function &f($x)` 的形参位都要识别。
        let text = "<?php\n$fn = fn($x) => $x * 2;\nfunction &getRef(&$item) { return $item; }\nfunction typed(string $name, int $age) {}\n";
        assert!(find_declaration(text, "x").is_some(), "箭头函数形参应识别");
        assert!(find_declaration(text, "item").is_some(), "引用返回函数形参应识别");
        assert!(find_declaration(text, "age").is_some(), "多形参第二个应识别");
        // 调用实参不得误判
        let call = "<?php\nfoo($x);\nnew Bar($x);\n";
        assert!(find_declaration(call, "x").is_none(), "调用实参不是形参声明");
    }

    #[test]
    fn mask_preserves_line_structure() {
        // 掩码必须保留换行——掩码文本与原文行结构一致，逐行处理才对得上行号。
        let text = "<?php\n\n/**\n * 发送验证码\n * @return void\n */\n$s = 'line1\nline2';\nfunction real() {}\n?>\n<div>\nclass Html\n</div>\n<?php\nfunction real2() {}\n";
        let masked = mask_comments_and_strings(text);
        assert_eq!(masked.lines().count(), text.lines().count(), "掩码不得改变行数：\n{masked}");
        assert!(masked.contains("function real()"), "{masked}");
        assert!(masked.contains("function real2()"), "{masked}");
        assert!(!masked.contains("Html"), "{masked}");
    }

    #[test]
    fn mask_handles_unterminated_and_malformed_without_panic() {
        for text in [
            "<?php define('X, 1);",
            "<?php /* unterminated class Foo",
            "<?php $s = 'unterminated",
            "<?php <<<EOT\nclass Foo",
            "<?php ?>",
            "<?",
            "",
            "<?php\n?>",
        ] {
            let _ = mask_comments_and_strings(text);
        }
    }

    // ===== define() 常量 =====

    #[test]
    fn define_single_double_backslash_space_uppercase() {
        for (text, name) in [
            ("<?php\ndefine('APP_DEBUG', true);\n", "APP_DEBUG"),
            ("<?php\ndefine(\"APP_DEBUG\", 1);\n", "APP_DEBUG"),
            ("<?php\n\\define('APP_DEBUG', true);\n", "APP_DEBUG"),
            ("<?php\ndefine ('APP_DEBUG', true);\n", "APP_DEBUG"),
            ("<?php\nDEFINE('APP_DEBUG', true);\n", "APP_DEBUG"),
            ("<?php\nif (!defined('APP_DEBUG')) define('APP_DEBUG', true);\n", "APP_DEBUG"),
            ("<?php\ndefine('APP_DEBUG', true, true);\n", "APP_DEBUG"),
        ] {
            let m = find_declaration(text, name);
            assert!(m.is_some(), "应找到 define 常量：{text:?}");
            assert_eq!(m.unwrap().kind, DeclKind::Define);
        }
    }

    #[test]
    fn define_in_string_or_comment_not_matched() {
        assert!(find_declaration("<?php\n$s = \"define('X', 1)\";\n", "X").is_none());
        assert!(find_declaration("<?php\n// define('X', 1)\n", "X").is_none());
        assert!(find_declaration("<?php\n/* define('X', 1); */\n", "X").is_none());
        assert!(find_declaration("<?php\n$s = <<<EOT\ndefine('X', 1);\nEOT;\n", "X").is_none());
    }

    #[test]
    fn define_dynamic_name_not_matched() {
        // define($name, 1) / define(NAME_CONST, 1) 无法静态解析，不硬猜。
        assert!(find_declaration("<?php\ndefine($name, 1);\n", "X").is_none());
        assert!(find_declaration("<?php\ndefine(NAME_CONST, 1);\n", "X").is_none());
    }

    #[test]
    fn define_method_call_not_matched() {
        // $obj->define('X', 1) / Foo::define('X', 1) 是方法调用。
        assert!(find_declaration("<?php\n$obj->define('X', 1);\n", "X").is_none());
        assert!(find_declaration("<?php\nFoo::define('X', 1);\n", "X").is_none());
    }

    #[test]
    fn define_name_is_case_sensitive() {
        let text = "<?php\ndefine('APP_DEBUG', true);\n";
        assert!(find_declaration(text, "APP_DEBUG").is_some());
        assert!(find_declaration(text, "app_debug").is_none());
    }

    // ===== 枚举 case =====

    #[test]
    fn enum_case_unit_and_backed_with_container() {
        let text = "<?php\nenum Status: string {\n    case Active = 'active';\n    case Inactive;\n}\n";
        let m = find_declaration(text, "Active").unwrap();
        assert_eq!(m.kind, DeclKind::EnumCase);
        assert_eq!(m.container.as_deref(), Some("Status"));
        let m = find_declaration(text, "Inactive").unwrap();
        assert_eq!(m.kind, DeclKind::EnumCase);
        assert_eq!(m.container.as_deref(), Some("Status"));
    }

    #[test]
    fn enum_case_with_attribute_and_docblock() {
        let text = "<?php\nenum Status: string {\n    /** 激活 */\n    #[Label('激活')]\n    case Active = 'active';\n}\n";
        let m = find_declaration(text, "Active").unwrap();
        assert_eq!(m.kind, DeclKind::EnumCase);
        assert_eq!(m.container.as_deref(), Some("Status"));
    }

    #[test]
    fn switch_case_label_not_enum_case() {
        // switch 的 `case FOO:` / `case FOO;` 都不是枚举 case 声明。
        let text = "<?php\nswitch ($x) {\n    case FOO: break;\n    case BAR; break;\n    default: break;\n}\n";
        assert!(find_declaration(text, "FOO").is_none(), "switch 的 case 不应被当作枚举 case");
        assert!(find_declaration(text, "BAR").is_none(), "switch 的 `case X;` 同样不是枚举 case");
    }

    #[test]
    fn switch_inside_enum_method_not_enum_case() {
        let text = "<?php\nenum Status: string {\n    case Active = 'active';\n    public function f($x) {\n        switch ($x) {\n            case FOO: break;\n        }\n    }\n}\n";
        assert!(find_declaration(text, "FOO").is_none(), "枚举内 switch 的 case 也不是枚举 case");
        assert!(find_declaration(text, "Active").is_some());
    }

    // ===== 常量 =====

    #[test]
    fn const_global_class_interface_trait() {
        let text = "<?php\nconst TOP = 1;\nclass A {\n    const C = 2;\n}\ninterface Iface {\n    const IC = 3;\n}\ntrait Tr {\n    const TC = 4;\n}\n";
        assert_eq!(kind_of(text, "TOP"), Some((DeclKind::Const, None)));
        assert_eq!(kind_of(text, "C"), Some((DeclKind::Const, Some("A".into()))));
        assert_eq!(kind_of(text, "IC"), Some((DeclKind::Const, Some("Iface".into()))));
        assert_eq!(kind_of(text, "TC"), Some((DeclKind::Const, Some("Tr".into()))));
    }

    #[test]
    fn const_typed_forms_php83() {
        let text = "<?php\nclass Config {\n    const int MAX_SIZE = 100;\n    public const string NAME = 'x';\n    protected const ?string NICK = null;\n    const int|string UNION = 1;\n    const \\App\\Typed TYPED = 1;\n}\n";
        for name in ["MAX_SIZE", "NAME", "NICK", "UNION", "TYPED"] {
            let m = find_declaration(text, name);
            assert!(m.is_some(), "类型常量 {name} 应找到");
            assert_eq!(m.unwrap().container.as_deref(), Some("Config"));
        }
    }

    #[test]
    fn const_modifier_any_order() {
        // PHP 修饰符任意顺序：public final const 与 final public const 都合法。
        let text = "<?php\nclass A {\n    public final const PFC = 1;\n    final public const FPC = 2;\n}\n";
        assert!(find_declaration(text, "PFC").is_some());
        assert!(find_declaration(text, "FPC").is_some());
    }

    #[test]
    fn const_multi_decl_comma_list() {
        let text = "<?php\nconst A = 1, B = 2, C = 3;\n";
        assert!(find_declaration(text, "A").is_some());
        assert!(find_declaration(text, "B").is_some());
        assert!(find_declaration(text, "C").is_some());
        assert!(find_declaration(text, "D").is_none());
    }

    #[test]
    fn const_import_not_declaration() {
        assert!(find_declaration("<?php\nuse const App\\FOO;\n", "FOO").is_none());
    }

    #[test]
    fn const_name_is_case_sensitive() {
        let text = "<?php\nconst MAX_SIZE = 100;\n";
        assert!(find_declaration(text, "MAX_SIZE").is_some());
        assert!(find_declaration(text, "max_size").is_none());
    }

    // ===== 函数/方法 =====

    #[test]
    fn function_and_method_modifier_any_order() {
        let text = "<?php\nabstract class A {\n    abstract public static function absStatic();\n    public final static function pfs() {}\n    static public function sp() {}\n    public function &refRet() {}\n}\nfunction &topRef() {}\n";
        assert!(find_declaration(text, "absStatic").is_some(), "abstract public static function");
        assert!(find_declaration(text, "pfs").is_some(), "public final static function");
        assert!(find_declaration(text, "sp").is_some(), "static public function");
        assert!(find_declaration(text, "refRet").is_some(), "引用返回方法");
        assert!(find_declaration(text, "topRef").is_some(), "顶层引用返回函数");
        // 方法容器归属
        assert_eq!(kind_of(text, "pfs").unwrap().1.as_deref(), Some("A"));
        assert_eq!(kind_of(text, "topRef").unwrap().1, None, "顶层函数无容器");
    }

    #[test]
    fn function_docblock_and_line_comment_prefix() {
        let text = "<?php\n/** 文档 */\nfunction documented() {}\n// 行注释\nfunction commented() {}\n# 井号注释\nfunction hashed() {}\n";
        assert!(find_declaration(text, "documented").is_some(), "docblock 前缀不应影响识别");
        assert!(find_declaration(text, "commented").is_some(), "// 注释前缀不应影响识别");
        assert!(find_declaration(text, "hashed").is_some(), "# 注释前缀不应影响识别");
    }

    #[test]
    fn function_anonymous_and_use_not_matched() {
        let text = "<?php\n$f = function ($x) use ($y) {};\nuse function App\\imported;\n";
        assert!(find_declaration(text, "imported").is_none(), "use function 导入不是声明");
        // 匿名函数没有名字可悬停；但形参 $x 是真实声明位（悬停应出签名卡）。
        let m = find_declaration(text, "x").expect("匿名函数形参应识别");
        assert_eq!(m.kind, DeclKind::Property);
        // use 捕获列表是使用位不是形参声明。
        assert!(find_declaration(text, "y").is_none(), "use 捕获列表不是形参声明");
    }

    #[test]
    fn function_name_is_case_insensitive() {
        let text = "<?php\nfunction myHelper() {}\n";
        assert!(find_declaration(text, "myhelper").is_some(), "函数名大小写不敏感");
        assert!(find_declaration(text, "MYHELPER").is_some());
    }

    #[test]
    fn function_in_string_not_matched() {
        assert!(find_declaration("<?php\n$s = 'function fake() {}';\n", "fake").is_none());
    }

    // ===== 类/接口/trait/enum =====

    #[test]
    fn class_like_modifier_order_and_kinds() {
        let text = "<?php\nfinal readonly class Frc {}\nreadonly final class Rfc {}\nabstract class Abs {}\ninterface Iface extends A, B {}\ntrait Tr {}\nenum En: string {}\n";
        for name in ["Frc", "Rfc", "Abs", "Iface", "Tr", "En"] {
            assert_eq!(kind_of(text, name).map(|k| k.0), Some(DeclKind::ClassLike), "{name} 应识别为类声明");
        }
    }

    #[test]
    fn class_name_is_case_insensitive() {
        let text = "<?php\nclass UserModel {}\n";
        assert!(find_declaration(text, "usermodel").is_some());
    }

    #[test]
    fn anonymous_class_not_matched_as_named() {
        let text = "<?php\n$x = new class { public function m() {} };\n$y = new class extends Foo { public function n() {} };\n";
        // 匿名类没有类名；它的方法仍可抽（容器落到 extends 的 Foo 或 None）
        assert!(find_declaration(text, "Foo").is_none(), "extends 的父类名不是本文件的类声明");
        let m = find_declaration(text, "m").unwrap();
        assert_eq!(m.container, None, "匿名类方法无容器");
    }

    // ===== 属性 =====

    #[test]
    fn property_declaration_forms() {
        let text = "<?php\nclass User {\n    protected string $token = '';\n    public readonly int $age;\n    private ?array $tags = null;\n}\n";
        for name in ["token", "age", "tags"] {
            let m = find_declaration(text, name);
            assert!(m.is_some(), "属性 {name} 应找到");
            assert_eq!(m.unwrap().kind, DeclKind::Property);
        }
    }

    #[test]
    fn promoted_constructor_param_is_property() {
        let text = "<?php\nclass User {\n    public function __construct(private readonly string $name = '') {}\n}\n";
        let m = find_declaration(text, "name").unwrap();
        assert_eq!(m.kind, DeclKind::Property);
        assert_eq!(m.container.as_deref(), Some("User"));
    }

    #[test]
    fn property_hooks_php84() {
        let text = "<?php\nclass User {\n    public string $name { get => $this->name; set => $this->name = $value; }\n}\n";
        let m = find_declaration(text, "name").unwrap();
        assert_eq!(m.kind, DeclKind::Property);
    }

    #[test]
    fn variable_usages_not_properties() {
        let text = "<?php\nfunction f($token) {\n    return $token;\n}\necho $token;\nif ($token == 1) {}\n";
        assert!(find_declaration(text, "token").is_some(), "形参声明应识别（hover 出函数签名）");
        let text2 = "<?php\nfunction f() {\n    echo $token;\n    return $token;\n}\n";
        assert!(find_declaration(text2, "token").is_none(), "return/echo 后的变量使用不是声明");
    }

    #[test]
    fn property_name_is_case_sensitive() {
        let text = "<?php\nclass A {\n    public int $Count = 0;\n}\n";
        assert!(find_declaration(text, "Count").is_some());
        assert!(find_declaration(text, "count").is_none(), "属性名大小写敏感");
    }

    // ===== 对抗：假声明 =====

    #[test]
    fn adversarial_false_declarations_rejected() {
        let cases = [
            ("<?php\n$s = \"class Fake\";\n", "Fake"),
            ("<?php\n// class Fake\n", "Fake"),
            ("<?php\n/* function fake() {} */\n", "fake"),
            ("<?php\n$s = <<<EOT\nclass Fake {}\nconst FAKE = 1;\nEOT;\n", "Fake"),
            ("<?php\n$x = Foo::class;\n", "class"),
            ("<?php\n<div>class Html</div>\n", "Html"),
            ("<?php\nnamespace App;\nuse App\\class;\n", "class"),
            ("<?php\n$s = 'define(\"X\", 1)';\n", "X"),
        ];
        for (text, name) in cases {
            assert!(find_declaration(text, name).is_none(), "假声明不应命中：{text:?} name={name}");
        }
    }

    #[test]
    fn heredoc_with_decls_inside_not_matched() {
        let text = "<?php\n$code = <<<PHP\nclass InHeredoc {\n    const X = 1;\n}\nPHP;\nclass Real {}\n";
        assert!(find_declaration(text, "InHeredoc").is_none());
        assert!(find_declaration(text, "Real").is_some());
    }

    #[test]
    fn heredoc_terminator_flexible_php73() {
        let text = "<?php\n$code = <<<EOT\nclass Fake\n    EOT;\nclass Real {}\n";
        assert!(find_declaration(text, "Fake").is_none(), "缩进结束标签的灵活 heredoc 也应掩掉");
        assert!(find_declaration(text, "Real").is_some());
    }

    #[test]
    fn unicode_names_supported() {
        let text = "<?php\nfunction 中文函数() {}\nclass 中文类 {}\n";
        assert!(find_declaration(text, "中文函数").is_some());
        assert!(find_declaration(text, "中文类").is_some());
    }

    #[test]
    fn php_tag_variants() {
        let text = "<?PHP\nfunction upperTag() {}\n?>\n<div>html</div>\n<?= $x ?>\n<?php\nfunction afterHtml() {}\n";
        assert!(find_declaration(text, "upperTag").is_some(), "<?PHP 大写开标签");
        assert!(find_declaration(text, "afterHtml").is_some(), "HTML 段之后的声明");
    }

    #[test]
    fn malformed_inputs_no_panic() {
        for text in [
            "<?php const",
            "<?php function",
            "<?php class",
            "<?php case",
            "<?php define(",
            "<?php $",
            "<?php $x",
            "<?php enum E: {",
            "<?php function 中文",
            "const A = 1",
        ] {
            for name in ["", "x", "A", "函数", "$"] {
                let _ = find_declaration(text, name);
            }
        }
    }

    #[test]
    fn declaration_range_points_at_name() {
        let text = "<?php\nconst MAX_SIZE = 100;\n";
        let m = find_declaration(text, "MAX_SIZE").unwrap();
        assert_eq!(&text[m.ns..m.ne], "MAX_SIZE");
        let text = "<?php\ndefine('APP_DEBUG', true);\n";
        let m = find_declaration(text, "APP_DEBUG").unwrap();
        assert_eq!(&text[m.ns..m.ne], "APP_DEBUG");
    }

    #[test]
    fn large_input_stays_bounded() {
        // 512KB 噪声 + 一个真声明：线性扫描必须在合理步数内完成（fuel 纪律）。
        let mut text = String::from("<?php\n");
        for _ in 0..20_000 {
            text.push_str("$a = 1; $b = 2; // noise 注释内容 中文噪声\n");
        }
        text.push_str("function needle() {}\n");
        let m = find_declaration(&text, "needle");
        assert!(m.is_some());
    }

    #[test]
    fn byte_offset_at_multibyte_boundary_no_panic() {
        // 512KB 截断点落在多字节字符中间——extract_one_symbol 的截断必须回退字符边界。
        let mut text = String::from("<?php\n");
        while text.len() < 512 * 1024 + 16 {
            text.push_str("// 中文注释填充，边界安全测试。函数声明在后面。\n");
        }
        text.push_str("function needle() {}\n");
        // 直接调 decl_scan 不截断；截断逻辑在 app.rs —— 这里构造跨界文本验证不 panic
        let mut cut = 512 * 1024;
        while cut > 0 && !text.is_char_boundary(cut) {
            cut -= 1;
        }
        let _ = find_declaration(&text[..cut], "needle");
    }
}
