//! 从项目源码文本中提取函数/类定义行与紧邻的 docblock，供悬浮开关开启时
//! 为框架、自定义符号提供“来自源码”的悬浮内容。docblock 解析为结构化摘要/参数/返回。

pub struct Definition {
    pub signature: String,
    pub doc: Option<DocComment>,
}

/// 结构化 docblock：一句话标题 + 参数列表 + 返回 + 其余标注。
pub struct DocComment {
    pub summary: String,
    pub params: Vec<(String, String)>,
    /// (返回类型, 描述)。
    pub returns: Option<(String, String)>,
    pub extra: Vec<String>,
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

/// 清理一行 docblock：去掉 `/**`、`*/` 与行首 `*`。
fn clean_doc_line(line: &str) -> String {
    let mut s = line.trim();
    if let Some(rest) = s.strip_suffix("*/") { s = rest.trim_end(); }
    if let Some(rest) = s.strip_prefix("/**") { s = rest; }
    else if let Some(rest) = s.strip_prefix("/*") { s = rest; }
    else if let Some(rest) = s.strip_prefix('*') { s = rest; }
    s.trim().to_string()
}

fn docblock_lines(lines: &[&str], index: usize) -> Option<Vec<String>> {
    let mut i = index;
    while i > 0 {
        let previous = lines[i - 1].trim();
        if previous.is_empty() || previous.starts_with("#[") { i -= 1; continue; }
        if !previous.ends_with("*/") && !previous.starts_with("/**") { return None; }
        let mut block = vec![];
        while i > 0 {
            i -= 1;
            let current = lines[i].trim();
            block.push(clean_doc_line(current));
            if current.starts_with("/**") { break; }
            if i == 0 { return None; }
        }
        block.reverse();
        return Some(block);
    }
    None
}

/// 把 docblock 行解析为标题、参数、返回与其他标注。
pub fn parse_docblock(raw: &[String]) -> DocComment {
    let mut summary = Vec::new();
    let mut params = Vec::new();
    let mut returns = None;
    let mut extra = Vec::new();
    for line in raw {
        let text = line.trim();
        if let Some(rest) = text.strip_prefix("@param") {
            let words: Vec<&str> = rest.split_whitespace().collect();
            let name_at = words.iter().position(|w| w.starts_with('$'));
            let (head, tail) = match name_at {
                Some(at) => (words[..=at].join(" "), words[at + 1..].join(" ")),
                None => (words.join(" "), String::new()),
            };
            params.push((head.trim().to_string(), tail.trim().to_string()));
            continue;
        }
        if let Some(rest) = text.strip_prefix("@return") {
            let trimmed = rest.trim();
            // 首词为返回类型；泛型内含空格（如 array<int, string>）时不拆。
            let (kind, desc) = match trimmed.split_once(' ') {
                Some((head, tail)) if !head.ends_with(',') => (head.to_string(), tail.trim().to_string()),
                _ => (trimmed.to_string(), String::new()),
            };
            returns = Some((kind, desc));
            continue;
        }
        if text.starts_with('@') {
            extra.push(text.to_string());
            continue;
        }
        summary.push(text.to_string());
    }
    // 摘要段落：空行分段，段内用空格连接。
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current = String::new();
    for line in summary {
        if line.is_empty() {
            if !current.is_empty() { paragraphs.push(std::mem::take(&mut current)); }
        } else {
            if !current.is_empty() { current.push(' '); }
            current.push_str(line.trim());
        }
    }
    if !current.is_empty() { paragraphs.push(current); }
    DocComment { summary: paragraphs.join("\n\n"), params, returns, extra }
}

/// 提取 `name` 的第一条定义（签名行 + 紧邻 docblock）。
pub fn extract_definition(source: &str, name: &str) -> Option<Definition> {
    if name.is_empty() || name.len() > 128 { return None; }
    let lines: Vec<&str> = source.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        if !is_definition_line(line, name) { continue; }
        let signature = line.trim().trim_end_matches(['{', ';']).trim_end().to_string();
        let doc = docblock_lines(&lines, index).map(|raw| parse_docblock(&raw));
        return Some(Definition { signature, doc });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_function_signature_and_structured_doc() {
        let source = "<?php\n\n/**\n * 发送验证码\n * @param string $to 目标邮箱\n * @return void\n */\nfunction sendCode(string $to): void\n{\n}\n";
        let def = extract_definition(source, "sendCode").unwrap();
        assert_eq!(def.signature, "function sendCode(string $to): void");
        let doc = def.doc.unwrap();
        assert_eq!(doc.summary, "发送验证码");
        assert_eq!(doc.params, vec![("string $to".to_string(), "目标邮箱".to_string())]);
        assert_eq!(doc.returns, Some(("void".to_string(), String::new())));
        assert!(doc.extra.is_empty());
    }

    #[test]
    fn extracts_method_with_modifiers_and_skips_attributes() {
        let source = "<?php\nclass Login {\n    /** 登录入口 */\n    #[Route('/')]\n    public function index(): string\n    {\n    }\n}\n";
        let def = extract_definition(source, "index").unwrap();
        assert_eq!(def.signature, "public function index(): string");
        assert_eq!(def.doc.unwrap().summary, "登录入口");
    }

    #[test]
    fn docblock_cleans_markers_and_splits_tags() {
        let source = "<?php\n/**\n * api返回失败\n *\n * @param string $msg 描述\n * @param int $code 错误码\n * @return Response 响应体\n * @see apiOk()\n */\nfunction apiFailed($msg, $code) {}\n";
        let def = extract_definition(source, "apiFailed").unwrap();
        let doc = def.doc.unwrap();
        assert_eq!(doc.summary, "api返回失败");
        assert_eq!(doc.params.len(), 2);
        assert_eq!(doc.params[1], ("int $code".to_string(), "错误码".to_string()));
        assert_eq!(doc.returns, Some(("Response".to_string(), "响应体".to_string())));
        assert_eq!(doc.extra, vec!["@see apiOk()".to_string()]);
    }

    #[test]
    fn extracts_class_declaration() {
        let source = "<?php\n/** 用户模型 */\nfinal class UserModel extends Model\n{\n}\n";
        let def = extract_definition(source, "UserModel").unwrap();
        assert_eq!(def.signature, "final class UserModel extends Model");
        assert_eq!(def.doc.unwrap().summary, "用户模型");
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
