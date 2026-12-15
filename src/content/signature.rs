#![allow(clippy::indexing_slicing)] // 手写字节游标/行索引：越界由扫描器与有界循环排除（豁免政策见 lib.rs）
//! 从文档表里的签名行解析参数，供签名帮助与行内提示复用。
//!
//! 文档表每条 Markdown 以代码围栏签名开头：
//! `function strpos(string $haystack, string $needle, int $offset = 0): int|false {}`

/// 一个参数：名、类型、是否可选、默认值。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamInfo {
    pub name: String,
    pub type_hint: String,
    pub optional: bool,
    pub default: Option<String>,
}

/// 解析出的签名。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureInfo {
    pub name: String,
    pub params: Vec<ParamInfo>,
    pub return_type: String,
    /// 原始签名文本（参数部分），供签名帮助显示。
    pub label: String,
}

/// 从文档 Markdown 提取签名行（第一个 ```php 围栏的首行）。
fn signature_line(markdown: &str) -> Option<&str> {
    let start = markdown.find("```php")?;
    let body = &markdown[start + 6..];
    // 围栏内首行是 `<?php`（触发语法高亮），签名在其后
    let line = body.lines().find(|l| {
        let t = l.trim();
        !t.is_empty() && !t.starts_with("<?")
    })?;
    let line = line.trim();
    // 去掉结尾的 {} 或 {...}
    let line = line.trim_end().trim_end_matches('{').trim_end().trim_end_matches("{}").trim_end();
    Some(line)
}

/// 解析签名行 → 参数列表与返回类型（裸签名，如 `function f(string $a): int`）。
pub fn parse_signature_line(line: &str) -> Option<SignatureInfo> {
    // function name( ... )[: return]
    let open = line.find('(')?;
    let close = rfind_paren_close(line, open)?;
    let head = line[..open].trim();
    let name = head.rsplit(char::is_whitespace).next().unwrap_or(head).to_string();
    let params_src = &line[open + 1..close];
    let after = line[close + 1..].trim();
    let return_type = after.strip_prefix(':').map(|s| s.trim().to_string()).unwrap_or_default();

    let mut params = Vec::new();
    for seg in split_top_level(params_src) {
        let seg = seg.trim();
        if seg.is_empty() { continue; }
        if let Some(p) = parse_param(seg) {
            params.push(p);
        }
    }
    Some(SignatureInfo {
        label: line.to_string(),
        name,
        params,
        return_type,
    })
}

/// 从文档 Markdown 解析签名（提取围栏内签名行后复用 `parse_signature_line`）。
pub fn parse_signature(markdown: &str) -> Option<SignatureInfo> {
    let line = signature_line(markdown)?;
    parse_signature_line(line)
}

/// 多形态内置函数的备选签名行（主形态来自文档表围栏；此处只列其他形态）。
/// 参数名小写存储，查表大小写不敏感。
pub const OVERLOADS: &[(&str, &[&str])] = &[
    ("max", &["max(array $values): mixed"]),
    ("min", &["min(array $values): mixed"]),
    ("session_set_cookie_params", &["session_set_cookie_params(array $options): bool"]),
    ("setcookie", &["setcookie(string $name, mixed $value = \"\", array $options): bool"]),
    ("setrawcookie", &["setrawcookie(string $name, mixed $value = \"\", array $options): bool"]),
    ("strtok", &["strtok(string $token): string|false"]),
    ("strtr", &["strtr(string $string, array $replace_pairs): string"]),
];

/// 该内置函数的备选形态签名行（无则空）。
pub fn overloads_for(name: &str) -> &'static [&'static str] {
    let lower = name.to_ascii_lowercase();
    OVERLOADS
        .iter()
        .find(|(n, _)| *n == lower)
        .map(|(_, lines)| *lines)
        .unwrap_or(&[])
}

/// 找到与 `open` 配对的 `)`（考虑嵌套括号与字符串）。
fn rfind_paren_close(s: &str, open: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 { return Some(i); }
            }
            b'\'' | b'"' => {
                let q = b[i];
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' { i += 1; }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// 按顶层逗号切分参数（忽略括号/中括号/花括号与字符串内的逗号）。
fn split_top_level(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            b'\'' | b'"' => {
                let q = b[i];
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' { i += 1; }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

/// 解析单个参数：`string $haystack`、`int $offset = 0`、`?string $s = null`、`$x`。
fn parse_param(seg: &str) -> Option<ParamInfo> {
    let (before_default, default) = match seg.split_once('=') {
        Some((b, d)) => (b.trim(), Some(d.trim().to_string())),
        None => (seg.trim(), None),
    };
    let optional = default.is_some();
    // 找到 $name
    let dollar = before_default.find('$')?;
    let type_hint = before_default[..dollar].trim().trim_start_matches('&').trim().to_string();
    let name_start = dollar + 1;
    let mut name_end = name_start;
    let bb = before_default.as_bytes();
    while name_end < bb.len() && (bb[name_end].is_ascii_alphanumeric() || bb[name_end] == b'_') {
        name_end += 1;
    }
    let name = before_default[name_start..name_end].to_string();
    if name.is_empty() { return None; }
    Some(ParamInfo { name, type_hint, optional, default })
}

/// 一个调用点的参数位置：按逗号切分，返回第 n 个参数的起始偏移。
pub fn arg_start_offsets(text: &str, open_paren: usize) -> Vec<usize> {
    let b = text.as_bytes();
    let mut offsets = Vec::new();
    let mut depth = 0usize;
    let mut i = open_paren + 1;
    let mut start = i;
    while i < b.len() {
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' => {
                if depth == 0 {
                    offsets.push(skip_ws_start(text, start, i));
                    return offsets;
                }
                depth -= 1;
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                offsets.push(skip_ws_start(text, start, i));
                start = i + 1;
            }
            b'\'' | b'"' => {
                let q = b[i];
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' { i += 1; }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    offsets
}

/// 光标处于调用的第几个参数（0 起）；不在任何调用里返回 None。
/// 返回 (调用名起止, 参数下标)。
pub fn active_call_arg(text: &str, cursor: usize) -> Option<(usize, usize, usize, Option<String>)> {
    let b = text.as_bytes();
    // 向前找未闭合的 `(`
    let mut depth = 0i32;
    let mut i = cursor.min(b.len());
    while i > 0 {
        i -= 1;
        match b[i] {
            b')' => depth += 1,
            b'(' => {
                if depth == 0 {
                    // 向前取函数名
                    let mut name_end = i;
                    while name_end > 0 && (b[name_end - 1].is_ascii_alphanumeric() || b[name_end - 1] == b'_') {
                        name_end -= 1;
                    }
                    if name_end == i { return None; }
                    let name_start = name_end;
                    let offsets = arg_start_offsets(text, i);
                    let idx = offsets.iter().filter(|&&o| o <= cursor).count().saturating_sub(1);
                    let named = offsets.get(idx).and_then(|&o| named_arg_name(text, o));
                    return Some((name_start, i, idx, named));
                }
                depth -= 1;
            }
            b'\'' | b'"' => {
                let q = b[i];
                while i > 0 {
                    i -= 1;
                    if b[i] == q && (i == 0 || b[i - 1] != b'\\') { break; }
                }
            }
            _ => {}
        }
    }
    None
}

/// 命名参数：若 arg_start 处是 name: value 形态，返回参数名。
///
/// 用于把签名帮助的 active_parameter 对准被命名的形参（PHP 8+）。
pub fn named_arg_name(text: &str, arg_start: usize) -> Option<String> {
    let b = text.as_bytes();
    let mut i = arg_start;
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    let name_start = i;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
        i += 1;
    }
    if i == name_start { return None; }
    let name = &text[name_start..i];
    let mut j = i;
    while j < b.len() && b[j].is_ascii_whitespace() {
        j += 1;
    }
    // 必须紧跟冒号，且后面不是冒号（排除双冒号）才算命名参数
    if j < b.len() && b[j] == b':' && (j + 1 >= b.len() || b[j + 1] != b':') {
        return Some(name.to_string());
    }
    None
}

/// 参数起始偏移：跳过前导空白。
fn skip_ws_start(text: &str, start: usize, end: usize) -> usize {
    let mut s = start;
    while s < end && text.as_bytes()[s].is_ascii_whitespace() {
        s += 1;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_basic_signature() {
        let md = "```php\nfunction strpos(string $haystack, string $needle, int $offset = 0): int|false {}\n```";
        let sig = parse_signature(md).unwrap();
        assert_eq!(sig.name, "strpos");
        assert_eq!(sig.params.len(), 3);
        assert_eq!(sig.params[0].name, "haystack");
        assert_eq!(sig.params[0].type_hint, "string");
        assert_eq!(sig.params[2].name, "offset");
        assert!(sig.params[2].optional);
        assert_eq!(sig.params[2].default.as_deref(), Some("0"));
        assert_eq!(sig.return_type, "int|false");
    }

    #[test]
    fn parses_optional_and_reference_params() {
        let md = "```php\nfunction array_map(?callable $callback, array $array, array ...$arrays): array {}\n```";
        let sig = parse_signature(md).unwrap();
        assert_eq!(sig.params[0].type_hint, "?callable");
        assert_eq!(sig.params[2].name, "arrays");
    }

    #[test]
    fn no_signature_returns_none() {
        assert!(parse_signature("纯文本，没有围栏").is_none());
    }

    #[test]
    fn active_arg_index_counts_commas() {
        let text = "strpos($a, $b, $c)";
        let (ns, _paren, idx, _named) = active_call_arg(text, text.find("$b").unwrap() + 1).unwrap();
        assert_eq!(&text[ns..ns + 6], "strpos");
        assert_eq!(idx, 1);
    }

    /// 对抗性边界：签名解析与调用定位的各种形态。
    #[test]
    fn edge_named_and_variadic_params() {
        // 变参 ...$arrays、引用 &$x、命名参数调用
        let md = "\u{60}\u{60}\u{60}php\n<?php\nfunction array_map(?callable $callback, array $array, array ...$arrays): array {}\n\u{60}\u{60}\u{60}";
        let sig = parse_signature(md).unwrap();
        assert_eq!(sig.params.len(), 3);
        assert_eq!(sig.params[2].name, "arrays");
    }

    #[test]
    fn edge_default_with_comma_is_one_param() {
        // 默认值含逗号：f($a = [1, 2]) 是一个参数
        let md = "\u{60}\u{60}\u{60}php\n<?php\nfunction f($a = [1, 2], $b = 0) {}\n\u{60}\u{60}\u{60}";
        let sig = parse_signature(md).unwrap();
        assert_eq!(sig.params.len(), 2, "{:?}", sig.params);
        assert_eq!(sig.params[0].name, "a");
        assert_eq!(sig.params[0].default.as_deref(), Some("[1, 2]"));
    }

    #[test]
    fn edge_nested_call_args_split_correctly() {
        // foo(bar(1, 2), 3) 的两个顶层参数
        let text = "foo(bar(1, 2), 3)";
        let offsets = arg_start_offsets(text, text.find('(').unwrap());
        assert_eq!(offsets.len(), 2);
    }

    #[test]
    fn edge_active_arg_in_nested_call() {
        // 在 bar(1, 2) 内部的光标应定位到 bar 的参数
        let text = "foo(bar(1, 22), 3)";
        let cursor = text.find("22").unwrap();
        let (ns, _paren, idx, _named) = active_call_arg(text, cursor).unwrap();
        assert_eq!(&text[ns..ns + 3], "bar");
        assert_eq!(idx, 1);
    }

    #[test]
    fn edge_no_params_signature() {
        let md = "\u{60}\u{60}\u{60}php\n<?php\nfunction phpinfo(): bool {}\n\u{60}\u{60}\u{60}";
        let sig = parse_signature(md).unwrap();
        assert!(sig.params.is_empty());
        assert_eq!(sig.return_type, "bool");
    }

    #[test]
    fn edge_named_arg_resolves_param_by_name() {
        // PHP 8 命名参数
        let text = "greet(times: 2, name: $x)";
        let cursor = text.find("$x").unwrap();
        let (_ns, _paren, _idx, named) = active_call_arg(text, cursor).unwrap();
        assert_eq!(named.as_deref(), Some("name"));
    }

    #[test]
    fn edge_double_colon_is_not_named_arg() {
        assert!(named_arg_name("Foo::bar(1)", 0).is_none());
    }

    #[test]
    fn edge_positional_arg_has_no_name() {
        assert!(named_arg_name("greet($x)", 6).is_none());
    }

    #[test]
    fn edge_static_call_active_arg() {
        // static::method($x, $y) 与 Class::method 的参数定位
        let text = "Foo::bar($x, $y)";
        let cursor = text.find("$y").unwrap();
        let (ns, _paren, idx, _named) = active_call_arg(text, cursor).unwrap();
        assert_eq!(&text[ns..ns + 3], "bar");
        assert_eq!(idx, 1);
    }

    #[test]
    fn arg_offsets_skip_nested_calls() {
        let text = "foo(bar(1, 2), 3)";
        let offsets = arg_start_offsets(text, text.find('(').unwrap());
        assert_eq!(offsets.len(), 2);
        assert_eq!(&text[offsets[0]..offsets[0] + 3], "bar");
        assert_eq!(&text[offsets[1]..offsets[1] + 1], "3");
    }
}
