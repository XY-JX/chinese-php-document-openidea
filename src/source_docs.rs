//! 从项目源码文本中提取函数/类定义行与紧邻的 docblock，供悬浮开关开启时
//! 为框架、自定义符号提供“来自源码”的悬浮内容。

pub struct Definition {
    pub signature: String,
    pub doc: Option<String>,
}

const MODIFIERS: &[&str] = &["abstract ", "final ", "readonly ", "public ", "protected ", "private ", "static "];
const CLASS_KINDS: &[&str] = &["class", "interface", "trait", "enum"];

fn strip_modifiers(line: &str) -> &str {
    let mut rest = line.trim_start();
    loop {
        match MODIFIERS.iter().find(|m| rest.get(..m.len()).is_some_and(|prefix| prefix.eq_ignore_ascii_case(m))) {
            Some(modifier) => rest = rest[modifier.len()..].trim_start(),
            None => return rest,
        }
    }
}

fn word_starts_with(text: &str, name: &str) -> bool {
    let Some(head) = text.get(..name.len()) else { return false; };
    if !head.eq_ignore_ascii_case(name) { return false; }
    text[name.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '\\')
}

fn is_definition_line(line: &str, name: &str) -> bool {
    let rest = strip_modifiers(line);
    if let Some(after) = rest.strip_prefix("function") {
        if after.starts_with(|c: char| c.is_whitespace()) {
            let callee = after.trim_start().trim_start_matches('&').trim_start();
            return word_starts_with(callee, name) && callee[name.len()..].trim_start().starts_with('(');
        }
    }
    for kind in CLASS_KINDS {
        if let Some(after) = rest.strip_prefix(*kind) {
            if after.starts_with(|c: char| c.is_whitespace()) {
                return word_starts_with(after.trim_start(), name);
            }
        }
    }
    false
}

fn docblock_above(lines: &[&str], index: usize) -> Option<String> {
    let mut i = index;
    while i > 0 {
        let previous = lines[i - 1].trim();
        if previous.is_empty() || previous.starts_with("#[") { i -= 1; continue; }
        if !previous.ends_with("*/") { return None; }
        let mut block = vec![];
        while i > 0 {
            i -= 1;
            let current = lines[i].trim();
            block.push(current.trim_start_matches(['*', ' ']).to_string());
            if current.starts_with("/**") { break; }
            if i == 0 { return None; }
        }
        block.reverse();
        let text = block.join("\n").trim().to_string();
        return (!text.is_empty()).then_some(text);
    }
    None
}

/// 提取 `name` 的第一条定义（签名行 + 紧邻 docblock）。
pub fn extract_definition(source: &str, name: &str) -> Option<Definition> {
    if name.is_empty() || name.len() > 128 { return None; }
    let lines: Vec<&str> = source.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        if !is_definition_line(line, name) { continue; }
        let signature = line.trim().trim_end_matches(['{', ';']).trim_end().to_string();
        return Some(Definition { signature, doc: docblock_above(&lines, index) });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_function_signature_and_docblock() {
        let source = "<?php\n\n/**\n * 发送验证码\n * @return void\n */\nfunction sendCode(string $to): void\n{\n}\n";
        let def = extract_definition(source, "sendCode").unwrap();
        assert_eq!(def.signature, "function sendCode(string $to): void");
        assert!(def.doc.unwrap().contains("发送验证码"));
    }

    #[test]
    fn extracts_method_with_modifiers_and_skips_attributes() {
        let source = "<?php\nclass Login {\n    /** 登录入口 */\n    #[Route('/')]\n    public function index(): string\n    {\n    }\n}\n";
        let def = extract_definition(source, "index").unwrap();
        assert_eq!(def.signature, "public function index(): string");
        assert!(def.doc.unwrap().contains("登录入口"));
    }

    #[test]
    fn extracts_class_declaration() {
        let source = "<?php\n/** 用户模型 */\nfinal class UserModel extends Model\n{\n}\n";
        let def = extract_definition(source, "UserModel").unwrap();
        assert_eq!(def.signature, "final class UserModel extends Model");
    }

    #[test]
    fn name_must_match_exactly() {
        let source = "<?php\nfunction sendCodeX() {}\nfunction send(string $x) {}\n";
        assert!(extract_definition(source, "sendCode").is_none());
        assert!(extract_definition(source, "sendCodeX").is_some());
        let def = extract_definition(source, "send").unwrap();
        assert!(def.signature.contains("function send(string"));
    }

    #[test]
    fn definition_without_docblock_still_works() {
        let source = "<?php\nfunction helper() {}\n";
        let def = extract_definition(source, "helper").unwrap();
        assert!(def.doc.is_none());
    }
}
