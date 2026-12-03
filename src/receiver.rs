//! 方法调用接收者的轻量解析：`$var->`、`Name::`、`$this->`、`self::`。
//! 不做完整类型推导，只取参数类型提示、new 赋值与所在类声明，用于悬浮卡片消歧。

pub enum Receiver {
    This,
    Class(String),
    Variable(String),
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
    let mut end = start;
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
    }
}

fn enclosing_class(source: &str, offset: usize) -> Option<String> {
    let before = source.get(..offset)?;
    for line in before.lines().rev() {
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
    for needle in [format!("${var}"), var.to_string()] {
        let mut at = before.len();
        while let Some(found) = find_word(before, &needle, at) {
            let line_start = before[..found].rfind('\n').map(|i| i + 1).unwrap_or(0);
            let line_end = before[found..].find('\n').map(|i| found + i).unwrap_or(before.len());
            let line = &before[line_start..line_end];
            let local = found - line_start;
            if let Some(kind) = typed_on_line(line, local, &needle) {
                return Some(kind);
            }
            if let Some(kind) = new_on_line(line, local) {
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
}
