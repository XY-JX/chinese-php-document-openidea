#![allow(clippy::indexing_slicing)] // 手写字节游标/行索引：越界由扫描器与有界循环排除（豁免政策见 lib.rs）
//! 仅做保守的调用位置识别，不替代 PHP 语言服务的符号解析。

#[derive(Debug, PartialEq, Eq)]
pub struct Call {
    pub name: String,
    pub start: usize,
    pub end: usize,
}

/// 将协议的 UTF-16 行列转换为 UTF-8 字节位置，拒绝跨行和半个代理对。
fn byte_offset(source: &str, line: u32, character: u32) -> Option<usize> {
    let mut start = 0;
    for _ in 0..line {
        start += source.get(start..)?.find('\n')? + 1;
    }
    let text = source.get(start..)?.split('\n').next()?.trim_end_matches('\r');
    let mut column = 0;
    for (offset, ch) in text.char_indices() {
        if column == character { return Some(start + offset); }
        column = column.saturating_add(u32::try_from(ch.len_utf16()).unwrap_or(u32::MAX));
        if column > character { return None; }
    }
    (column == character).then_some(start + text.len())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Token { pub(crate) start: usize, pub(crate) end: usize, pub(crate) word: bool }

fn identifier(b: u8) -> bool { b.is_ascii_alphanumeric() || b == b'_' || b >= 128 }

fn heredoc_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 3;
    while bytes.get(i).is_some_and(|b| *b == b' ' || *b == b'\t') { i += 1; }
    let quote = bytes.get(i).copied().filter(|b| *b == b'\'' || *b == b'"');
    if quote.is_some() { i += 1; }
    let begin = i;
    while bytes.get(i).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') { i += 1; }
    if begin == i { return bytes.len(); }
    let label = &bytes[begin..i];
    if let Some(q) = quote {
        if bytes.get(i) != Some(&q) { return bytes.len(); }
        i += 1;
    }
    while bytes.get(i).is_some_and(|b| *b != b'\n') { i += 1; }
    while i < bytes.len() {
        i += 1;
        while bytes.get(i).is_some_and(|b| *b == b' ' || *b == b'\t') { i += 1; }
        if bytes.get(i..i + label.len()) == Some(label)
            && !bytes.get(i + label.len()).is_some_and(|b| identifier(*b)) {
            return i + label.len();
        }
        while bytes.get(i).is_some_and(|b| *b != b'\n') { i += 1; }
    }
    bytes.len()
}

pub(crate) fn tokenize(source: &str) -> Vec<Token> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut php = false;
    while i < bytes.len() {
        let rest = &bytes[i..];
        if !php {
            let long_tag = rest.get(..5).is_some_and(|tag| tag.eq_ignore_ascii_case(b"<?php"))
                && rest.get(5).is_none_or(|b| b.is_ascii_whitespace());
            if rest.starts_with(b"<?=") || long_tag {
                i += if long_tag { 5 } else { 3 };
                php = true;
                // 阻止跨 PHP / HTML 片段拼接成一次调用。
                out.push(Token { start: i, end: i, word: false });
            } else { i += 1; }
            continue;
        }
        if rest.starts_with(b"?>") {
            php = false;
            out.push(Token { start: i, end: i + 2, word: false });
            i += 2;
        } else if bytes[i].is_ascii_whitespace() {
            i += 1;
        } else if rest.starts_with(b"//") || (bytes[i] == b'#' && !rest.starts_with(b"#[")) {
            while i < bytes.len() && bytes[i] != b'\n' && !bytes[i..].starts_with(b"?>") { i += 1; }
        } else if rest.starts_with(b"/*") {
            i += 2;
            while i < bytes.len() && !bytes[i..].starts_with(b"*/") { i += 1; }
            i = (i + 2).min(bytes.len());
        } else if rest.starts_with(b"<<<") {
            let start = i;
            i = heredoc_end(bytes, i);
            out.push(Token { start, end: i, word: false });
        } else if matches!(bytes[i], b'\'' | b'"' | b'`') {
            let start = i;
            let quote = bytes[i];
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' { i = (i + 2).min(bytes.len()); }
                else if bytes[i] == quote { i += 1; break; }
                else { i += 1; }
            }
            out.push(Token { start, end: i, word: false });
        } else {
            let start = i;
            let word = identifier(bytes[i]);
            if word {
                while i < bytes.len() && identifier(bytes[i]) { i += 1; }
            } else {
                i += if rest.starts_with(b"?->") { 3 }
                    else if rest.starts_with(b"->") || rest.starts_with(b"::") { 2 }
                    else { 1 };
            }
            out.push(Token { start, end: i, word });
        }
    }
    out
}

/// 不依赖 PHP 分词器的单词定位：用于 Python/JS/Go 等其他语言的源码卡片。
pub fn plain_word_at(source: &str, line: u32, character: u32) -> Option<Call> {
    let offset = byte_offset(source, line, character)?;
    let bytes = source.as_bytes();
    let mut start = offset.min(bytes.len());
    while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_' || bytes[start - 1] == b'\\' || bytes[start - 1] >= 128) {
        start -= 1;
    }
    let mut end = offset.min(bytes.len());
    while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'\\' || bytes[end] >= 128) {
        end += 1;
    }
    let name = source.get(start..end)?;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' )
        || !name.as_bytes().first().is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_') {
        return None;
    }
    Some(Call { name: name.to_string(), start, end })
}

pub struct Analysis {
    pub call: Option<Call>,
    pub word: Option<Call>,
}

/// 一次分词同时给出全局函数调用与任意标识符的定位。
pub fn analyze(source: &str, line: u32, character: u32) -> Analysis {
    let Some(offset) = byte_offset(source, line, character) else {
        return Analysis { call: None, word: None };
    };
    let tokens = tokenize(source);
    analyze_at(source, offset, &tokens)
}

/// 用已分词结果定位调用/标识符（供缓存复用，避免重复全文分词）。
pub fn analyze_at(source: &str, offset: usize, tokens: &[Token]) -> Analysis {
    let word = tokens.iter()
        .find(|t| t.start <= offset && offset < t.end && t.word)
        .and_then(|t| word_from(source, t))
        .or_else(|| {
            // 字符串字面量内的标识符（define('NAME') 等）。
            let token = tokens.iter().find(|t| t.start <= offset && offset < t.end && !t.word)?;
            identifier_in_span(source, token.start, token.end, offset)
        });
    let call = function_call_at(tokens, source, offset);
    Analysis { call, word }
}

fn identifier_in_span(source: &str, start: usize, end: usize, offset: usize) -> Option<Call> {
    if offset < start || offset >= end { return None; }
    let bytes = source.as_bytes();
    let mut s = offset;
    while s > start && (bytes[s - 1].is_ascii_alphanumeric() || bytes[s - 1] == b'_') { s -= 1; }
    let mut e = offset;
    while e < end && (bytes[e].is_ascii_alphanumeric() || bytes[e] == b'_') { e += 1; }
    let name = source.get(s..e)?;
    if name.is_empty() || !(name.as_bytes()[0].is_ascii_alphabetic() || name.as_bytes()[0] == b'_') {
        return None;
    }
    Some(Call { name: name.to_string(), start: s, end: e })
}

fn word_from(source: &str, token: &Token) -> Option<Call> {
    let name = source.get(token.start..token.end)?;
    if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || !name.as_bytes().first().is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_') {
        return None;
    }
    Some(Call { name: name.to_string(), start: token.start, end: token.end })
}

fn function_call_at(tokens: &[Token], source: &str, offset: usize) -> Option<Call> {
    let n = tokens.iter().position(|t| t.start <= offset && offset < t.end && t.word)?;
    let token = &tokens[n];
    let name = source.get(token.start..token.end)?;
    if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || !name.as_bytes().first().is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_') {
        return None;
    }
    let value = |index: usize| source.get(tokens[index].start..tokens[index].end).unwrap_or("");
    if tokens.get(n + 1).is_none() || value(n + 1) != "(" { return None; }
    let mut previous = n.checked_sub(1);
    if previous.is_some_and(|p| value(p) == "\\") {
        previous = previous.and_then(|p| p.checked_sub(1));
        if previous.is_some_and(|p| tokens[p].word && !matches!(value(p).to_ascii_lowercase().as_str(),
            "return" | "echo" | "yield" | "throw" | "print" | "include" | "include_once"
            | "require" | "require_once" | "case" | "clone" | "from" | "exit" | "die"
            | "and" | "or" | "xor")) {
            return None;
        }
    }
    if previous.is_some_and(|p| matches!(value(p).to_ascii_lowercase().as_str(), "$" | "->" | "?->" | "::" | "\\" | "function" | "new" | "fn")) {
        return None;
    }
    if previous.is_some_and(|p| value(p) == "&" && p > 0 && value(p - 1).eq_ignore_ascii_case("function")) {
        return None;
    }
    Some(Call { name: name.to_ascii_lowercase(), start: token.start, end: token.end })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(source: &str, needle: &str) -> Option<Call> {
        let offset = source.rfind(needle).unwrap();
        let prefix = &source[..offset];
        let line = prefix.bytes().filter(|&b| b == b'\n').count() as u32;
        let column = prefix.rsplit('\n').next().unwrap().encode_utf16().count() as u32;
        analyze(source, line, column).call
    }

    fn at_word(source: &str, needle: &str) -> Option<Call> {
        let offset = source.rfind(needle).unwrap();
        let prefix = &source[..offset];
        let line = prefix.bytes().filter(|&b| b == b'\n').count() as u32;
        let column = prefix.rsplit('\n').next().unwrap().encode_utf16().count() as u32;
        analyze(source, line, column).word
    }

    #[test]
    fn ordinary_and_global_calls() {
        assert_eq!(at("<?php STRLEN ('中文');", "STRLEN").unwrap().name, "strlen");
        assert_eq!(at("<?php \\strlen('x');", "strlen").unwrap().name, "strlen");
        assert!(at("<?php strlen /*注释*/ ('x');", "strlen").is_some());
        assert!(at("<?= strlen('x') ?>", "strlen").is_some());
    }

    #[test]
    fn language_constructs_before_global_calls() {
        for prefix in ["print", "include", "include_once", "require", "require_once", "case", "clone"] {
            let source = format!("<?php {prefix} \\strlen('x');");
            assert!(at(&source, "strlen").is_some(), "{source}");
        }
    }

    #[test]
    fn utf16_and_crlf() {
        let source = "<?php\r\n/*😀中文*/ strlen('x');";
        let call = at(source, "strlen").unwrap();
        assert_eq!(&source[call.start..call.end], "strlen");
        assert_eq!(byte_offset("😀x", 0, 1), None);
        assert_eq!(byte_offset("😀x", 0, 2), Some(4));
        assert_eq!(byte_offset("a\r\nb", 0, 2), None);
        assert!(analyze(source, 100, 0).call.is_none());
        assert!(analyze(source, 0, 100).call.is_none());
    }

    #[test]
    fn no_strings_comments_or_html() {
        for source in [
            "<p>strlen('x')</p>", "<?php 'strlen(x)'", "<?php \"strlen(x)\"",
            "<?php `strlen(x)`", "<?php // strlen(x)", "<?php # strlen(x)",
            "<?php /* strlen(x) */", "<?php ?> strlen(x)",
            "<?php // comment ?> strlen(x)",
            "<?php $x = <<<'DOC'\nstrlen(x)\nDOC;",
            "<?php $x = <<<DOC\nstrlen(x)\n  DOC;",
        ] {
            assert!(at(source, "strlen").is_none(), "{source}");
        }
    }

    #[test]
    fn no_methods_declarations_or_dynamic_calls() {
        for source in [
            "<?php $x->strlen('x');", "<?php $x?->strlen('x');", "<?php X::strlen('x');",
            "<?php function strlen($x) {}", "<?php function &strlen($x) {}",
            "<?php new strlen();", "<?php $strlen('x');", "<?php Foo\\strlen('x');",
            "<?php \\Foo\\strlen('x');", "<?php strlen;", "<?php 中文strlen('x');",
        ] {
            assert!(at(source, "strlen").is_none(), "{source}");
        }
    }

    #[test]
    fn comments_do_not_hide_disallowed_predecessors() {
        assert!(at("<?php $x -> /* 注释 */ strlen('x');", "strlen").is_none());
        assert!(at("<?php function /* 注释 */ &strlen($x) {}", "strlen").is_none());
    }

    #[test]
    fn word_at_finds_methods_classes_and_plain_names() {
        assert_eq!(at_word("<?php $x->post();", "post").unwrap().name, "post");
        assert_eq!(at_word("<?php Login::run();", "Login").unwrap().name, "Login");
        assert_eq!(at_word("<?php Login::run();", "run").unwrap().name, "run");
        assert_eq!(at_word("<?php strlen('x');", "strlen").unwrap().name, "strlen");
        // 字符串内标识符可用于 define('NAME') 等常量定位。
        assert_eq!(at_word("<?php define('MY_CONST', 1);", "MY_CONST").unwrap().name, "MY_CONST");
    }

    #[test]
    fn resumes_after_heredoc_and_outside_php() {
        assert!(at("<?php $x = <<<TXT\nhi\nTXT;\nstrlen($x);", "strlen").is_some());
        assert!(at("<p>x</p><?php strlen('x'); ?>", "strlen").is_some());
        assert!(at("<?php echo 'x'; ?> html <?php strlen('x');", "strlen").is_some());
    }
}
