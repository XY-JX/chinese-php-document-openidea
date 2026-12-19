#![allow(clippy::indexing_slicing)] // 手写字节游标/行索引：越界由扫描器与有界循环排除（豁免政策见 lib.rs）
//! 方法调用接收者的轻量解析：`$var->`、`Name::`、`$this->`、`self::`。
//! 不做完整类型推导，只取参数类型提示、new 赋值与所在类声明，用于悬浮卡片消歧。

pub enum Receiver {
    This,
    Class(String),
    Variable(String),
    /// `$this->prop`（成员访问）：prop 是属性名，按属性声明的类型解析。
    Member(String),
}

/// 调用名之前若是 `->` / `?->` / `::`，返回接收者。
pub fn receiver_before(source: &str, offset: usize) -> Option<Receiver> {
    let before = source.get(..offset)?;
    let rest = before.trim_end();
    let rest = rest.strip_suffix("?->")
        .or_else(|| rest.strip_suffix("->"))
        .or_else(|| rest.strip_suffix("::"))
        .or_else(|| rest.strip_suffix('.'))?;
    let rest = rest.trim_end();
    let bytes = rest.as_bytes();
    let mut start = bytes.len();
    while start > 0 {
        let b = bytes[start - 1];
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'\\' || b >= 128 { start -= 1; } else { break; }
    }
    if start > 0 && bytes[start - 1] == b'$' { start -= 1; }
    let token = rest.get(start..)?;
    if token.is_empty() { return None; }
    if let Some(name) = token.strip_prefix('$') {
        return Some(if name == "this" { Receiver::This } else { Receiver::Variable(name.to_string()) });
    }
    // `$this->prop` 链：token 是属性名（调用箭头已剥，这里还剩链箭头）。
    // 只认 $this/self/static 基址，其他基址的属性在别的类里，不做猜测。
    if rest[..start].ends_with("->") {
        let head = rest[..start][..rest[..start].len() - 2].trim_end().trim_end_matches(['?', ':']);
        let word_start = head
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '\\' || !c.is_ascii()))
            .map_or(0, |i| i + 1);
        if matches!(&head[word_start..], "$this" | "self" | "static") {
            return Some(Receiver::Member(token.to_string()));
        }
    }
    match token {
        "self" | "static" => Some(Receiver::This),
        "parent" => None,
        _ => Some(Receiver::Class(token.to_string())),
    }
}

/// 取路径最后一段（短类名），`Foo\Bar` → `Bar`。
pub fn short_name(name: &str) -> &str {
    name.rsplit('\\').next().unwrap_or(name)
}

fn word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'\\' || b >= 128
}

fn preceding_word(text: &str, at: usize) -> Option<&str> {
    let bytes = text.as_bytes();
    let mut start = at.min(bytes.len());
    while start > 0 && bytes[start - 1] == b' ' { start -= 1; }
    let end = start;
    while start > 0 && word_char(bytes[start - 1]) { start -= 1; }
    text.get(start..end).filter(|w| !w.is_empty())
}

fn is_word_at(text: &str, word: &str, at: usize) -> bool {
    let end = at + word.len();
    if text.get(at..end) != Some(word) { return false; }
    let before_ok = at == 0 || !word_char(text.as_bytes()[at - 1]);
    let after_ok = text.as_bytes().get(end).is_none_or(|b| !word_char(*b));
    before_ok && after_ok
}

fn find_word(text: &str, word: &str, from: usize) -> Option<usize> {
    let mut at = from;
    while let Some(found) = text.get(..at).and_then(|head| head.rfind(word)) {
        if is_word_at(text, word, found) { return Some(found); }
        at = found;
    }
    None
}

/// 解析 `name` 在调用点所属的类短名：$this 取所在类，$var 取最近的类型提示或 new 赋值。
pub fn resolve_class(source: &str, offset: usize, receiver: &Receiver) -> Option<String> {
    match receiver {
        Receiver::This => enclosing_class(source, offset),
        Receiver::Class(name) => Some(short_name(name).to_string()),
        Receiver::Variable(var) => variable_type(source, offset, var),
        // 属性的类型就是成员调用的接收者类：声明/构造器提升/@var 都按局部变量同法回溯。
        Receiver::Member(prop) => variable_type(source, offset, prop),
    }
}

/// 向前回溯的上限（候选数）：类型提示、@var、new 赋值、所在类声明都紧邻调用点；
/// 无界回扫在大文件 × 多调用点上是 O(n²)（0.5.21 fuel 崩溃根因），越界按解析不出处理（宁缺）。
const LOOKBACK_MATCHES: usize = 16;

fn enclosing_class(source: &str, offset: usize) -> Option<String> {
    let before = source.get(..offset)?;
    // 类声明总在调用点上方不远处；无界行回扫在大文件上是 O(n²)。
    for line in before.lines().rev().take(LOOKBACK_MATCHES * 16) {
        for keyword in ["class", "trait", "interface", "enum"] {
            if let Some(at) = find_word(line, keyword, line.len()) {
                let rest = &line[at + keyword.len()..];
                let name = rest.split_whitespace().next()
                    .map(|w| w.split(['<', '(']).next().unwrap_or(w).trim());
                if let Some(name) = name.filter(|n| !n.is_empty()) {
                    return Some(short_name(name).to_string());
                }
            }
        }
    }
    None
}

fn variable_type(source: &str, offset: usize, var: &str) -> Option<String> {
    let before = source.get(..offset)?;
    let floor = before.len().saturating_sub(8 * 1024);
    for needle in [format!("${var}"), var.to_string()] {
        let mut at = before.len();
        let mut budget = LOOKBACK_MATCHES;
        while budget > 0 {
            let Some(found) = find_word(before, &needle, at) else { break };
            budget -= 1;
            if found < floor {
                break;
            }
            let line_start = before[..found].rfind('\n').map_or(0, |i| i + 1);
            let line_end = before[found..].find('\n').map_or(before.len(), |i| found + i);
            let line = &before[line_start..line_end];
            let local = found - line_start;
            if let Some(kind) = typed_on_line(line, local, &needle) {
                return Some(kind);
            }
            if let Some(kind) = new_on_line(line, local) {
                return Some(kind);
            }
            // 无类型声明（`private $x;` 之类，无调用括号）：类型在上方 docblock 的 @var 行。
            if needle.starts_with('$') && !line.contains('(') && let Some(kind) = var_on_prev_lines(before, line_start) {
                return Some(kind);
            }
            at = found;
        }
    }
    None
}

/// 行内 `Type $var` / `name: Type` 形式（参数/属性/@var）的类型。
fn typed_on_line(line: &str, local: usize, needle: &str) -> Option<String> {
    let trimmed = line.trim_start();
    if let Some(rest) = trimmed.strip_prefix("@var") {
        let kind = rest.split_whitespace().next()?;
        return Some(type_short(kind));
    }
    // TS/Python：`name: Type` 取冒号后的类型。
    let after = line.get(local + needle.len()..)?.trim_start();
    if let Some(rest) = after.strip_prefix(':') {
        let kind = rest.trim_start().split([',', ')', '=']).next()?.trim();
        if !kind.is_empty() && !kind.contains('$') {
            return Some(type_short(kind.trim_start_matches('?')));
        }
    }
    let head = preceding_word(line, local)?;
    if head == "new" { return None; }
    // 可见性/修饰词不是类型（`private $x;` 无类型声明，类型在上一行 @var）。
    if matches!(head, "public" | "private" | "protected" | "static" | "var" | "readonly" | "abstract" | "final") {
        return None;
    }
    let kind = head.trim_start_matches('?').split('|').next().unwrap_or(head);
    if kind.is_empty() || kind.contains('$') { return None; }
    Some(type_short(kind))
}

/// 行内 `$var = new Type` / `= Type(` 的类型。
fn new_on_line(line: &str, local: usize) -> Option<String> {
    let rest = line.get(local..)?;
    let eq = rest.find('=')?;
    let after = rest[eq + 1..].trim_start();
    if !after.starts_with("new ") && !after.contains('(') { return None; }
    let tail = after.strip_prefix("new ").unwrap_or(after).trim_start();
    let token: String = tail.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '\\' || !c.is_ascii()).collect();
    (!token.is_empty()).then(|| type_short(&token))
}

/// 上方 docblock 的 `@var Type`（`/** @var Type */` 单行或 `* @var Type` 多行）。
fn var_on_prev_lines(before: &str, line_start: usize) -> Option<String> {
    for prev in before[..line_start].lines().rev().take(3) {
        if let Some(at) = prev.find("@var") {
            let kind = prev[at + 4..].split_whitespace().next()?;
            return Some(type_short(kind.trim_start_matches('?')));
        }
        let trimmed = prev.trim();
        if trimmed.is_empty() || trimmed.starts_with('*') || trimmed.starts_with("/*") || trimmed.ends_with("*/") {
            continue;
        }
        break;
    }
    None
}

fn type_short(kind: &str) -> String {
    short_name(kind.split('<').next().unwrap_or(kind)).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_receivers() {
        let source = "<?php $this->post(); Foo::post(); $x?->post(); A\\B::post(); self::post();";
        assert!(matches!(receiver_before(source, source.rfind("post(); Foo").unwrap()), Some(Receiver::This)));
        assert!(matches!(receiver_before(source, source.rfind("post(); $x").unwrap()), Some(Receiver::Class(_))));
        assert!(matches!(receiver_before(source, source.rfind("post(); A").unwrap()), Some(Receiver::Variable(_))));
        assert!(matches!(receiver_before(source, source.rfind("post(); self").unwrap()), Some(Receiver::Class(_))));
        assert!(matches!(receiver_before(source, source.rfind("post();").unwrap()), Some(Receiver::This)));
        assert!(receiver_before("<?php post();", 6).is_none());
    }

    #[test]
    fn resolves_this_static_and_variables() {
        let source = "<?php\nclass Request {\n    public function f($other) {\n        $a = new Validator();\n        $this->post();\n        $other->post();\n        $a->post();\n        self::post();\n    }\n}\n";
        assert_eq!(resolve_class(source, source.rfind("self::post()").unwrap(), &Receiver::This).as_deref(), Some("Request"));
        // 无类型提示的参数解析不出类名，由调用方回退到候选列表。
        assert_eq!(resolve_class(source, source.rfind("$other->post()").unwrap() + 8, &Receiver::Variable("other".into())), None);
        assert_eq!(resolve_class(source, source.rfind("$a->post()").unwrap() + 4, &Receiver::Variable("a".into())).as_deref(), Some("Validator"));
        assert_eq!(resolve_class(source, 10, &Receiver::Class("webman\\http\\Request".into())).as_deref(), Some("Request"));
    }

    #[test]
    fn resolves_param_type_hints() {
        let source = "<?php\nfunction f(Request $req, ?Foo\\Bar $bar) {\n    $req->post();\n    $bar->post();\n}\n";
        assert_eq!(resolve_class(source, source.rfind("$req->post()").unwrap() + 6, &Receiver::Variable("req".into())).as_deref(), Some("Request"));
        assert_eq!(resolve_class(source, source.rfind("$bar->post()").unwrap() + 6, &Receiver::Variable("bar".into())).as_deref(), Some("Bar"));
    }

    #[test]
    fn resolves_this_property_chains() {
        // $this->prop->m()：属性声明/构造器提升/@var 的类型就是接收者类
        let typed = "<?php\nclass Svc {\n    private LimitService $limit;\n    public function f() {\n        $this->limit->isBanned();\n    }\n}\n";
        let at = typed.rfind("isBanned").unwrap();
        let receiver = receiver_before(typed, at).unwrap();
        assert!(matches!(receiver, Receiver::Member(_)), "应识别为属性访问");
        assert_eq!(resolve_class(typed, at, &receiver).as_deref(), Some("LimitService"));

        let promoted = "<?php\nclass Svc {\n    public function __construct(private LimitService $limit) {}\n    public function f() {\n        $this->limit->isBanned();\n    }\n}\n";
        let at = promoted.rfind("isBanned").unwrap();
        assert_eq!(
            resolve_class(promoted, at, &receiver_before(promoted, at).unwrap()).as_deref(),
            Some("LimitService")
        );

        let docblock = "<?php\nclass Svc {\n    /** @var LimitService */\n    private $limit;\n    public function f() {\n        $this->limit->isBanned();\n    }\n}\n";
        let at = docblock.rfind("isBanned").unwrap();
        assert_eq!(
            resolve_class(docblock, at, &receiver_before(docblock, at).unwrap()).as_deref(),
            Some("LimitService")
        );
    }

    #[test]
    fn does_not_guess_foreign_property_chains() {
        // $other->limit 的属性在别的类里：宁可漏报不误报
        let source = "<?php\nclass Svc {\n    private LimitService $limit;\n    public function f($other) {\n        $other->limit->isBanned();\n    }\n}\n";
        let at = source.rfind("isBanned").unwrap();
        assert!(matches!(receiver_before(source, at), Some(Receiver::Class(_))));
    }
}
