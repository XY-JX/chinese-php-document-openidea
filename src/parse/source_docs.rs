#![allow(clippy::indexing_slicing)] // 手写字节游标/行索引：越界由扫描器与有界循环排除（豁免政策见 lib.rs）
//! 从项目源码文本中提取函数/类定义行与紧邻的 docblock，供悬浮开关开启时
//! 为框架、自定义符号提供“来自源码”的悬浮内容。docblock 解析为结构化摘要/参数/返回。

#[derive(Clone)]
pub struct Definition {
    pub signature: String,
    pub doc: Option<DocComment>,
    /// 弃用标记：`#[\Deprecated]` 属性或 docblock `@deprecated`（有消息则为消息文本）。
    pub deprecated: Option<String>,
}

/// 结构化 docblock：一句话标题 + 参数列表 + 返回 + 其余标注。
#[derive(Clone)]
pub struct DocComment {
    pub summary: String,
    pub params: Vec<(String, String)>,
    /// (返回类型, 描述)。
    pub returns: Option<(String, String)>,
    pub extra: Vec<String>,
}

const MODIFIERS: &[&str] = &["abstract ", "final ", "readonly ", "public ", "protected ", "private ", "static "];
const CLASS_KINDS: &[&str] = &["class", "interface", "trait", "enum"];

/// 关键字前缀剥离（大小写不敏感，后随空白才算）。
fn strip_kw<'a>(rest: &'a str, kw: &str) -> Option<&'a str> {
    let head = rest.get(..kw.len())?;
    if !head.eq_ignore_ascii_case(kw) {
        return None;
    }
    let after = &rest[kw.len()..];
    after.starts_with(|c: char| c.is_whitespace()).then_some(after)
}

/// PHP 8.3 类型常量 `const int NAME = 1`：目标串若以「类型 名字」两词开头且
/// 名字后是 `=`/`;`，跳过类型词返回名字部分；否则原样返回。
fn skip_leading_type(target: &str) -> &str {
    let bytes = target.as_bytes();
    let mut i = 0;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'\\' | b'|' | b'&' | b'?') || bytes[i] >= 128)
    {
        i += 1;
    }
    if i == 0 || i >= bytes.len() || !bytes[i].is_ascii_whitespace() {
        return target;
    }
    let rest = target[i..].trim_start();
    let w2 = rest.find(|c: char| !(c.is_alphanumeric() || c == '_' || c >= '\u{80}')).unwrap_or(rest.len());
    if w2 == 0 {
        return target;
    }
    let after_w2 = rest[w2..].trim_start();
    if after_w2.starts_with(['=', ';', ',']) { rest } else { target }
}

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

fn word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'\\' || b >= 128
}

/// 在 text 内从 from 向前找 `word` 的整词出现位置。
fn find_word(text: &str, word: &str, from: usize) -> Option<usize> {
    let mut at = from.min(text.len());
    while let Some(found) = text.get(..at).and_then(|head| head.rfind(word)) {
        let before_ok = found == 0 || !word_char(text.as_bytes()[found - 1]);
        let end = found + word.len();
        let after_ok = text.as_bytes().get(end).is_none_or(|b| !word_char(*b));
        if before_ok && after_ok { return Some(found); }
        at = found;
    }
    None
}

fn is_definition_line(masked_line: &str, raw_line: &str, name: &str) -> bool {
    let rest = strip_modifiers(masked_line);
    if let Some(after) = strip_kw(rest, "function") {
        let callee = after.trim_start().trim_start_matches('&').trim_start();
        if word_starts_with(callee, name) && callee[name.len()..].trim_start().starts_with('(') { return true; }
    }
    // 常量：const NAME = …（类常量可带修饰符；PHP 8.3 类型常量；多常量逗号列表）。
    if let Some(after) = strip_kw(rest, "const") {
        let target = skip_leading_type(after.trim_start());
        // 逗号列表：`const A = 1, B = 2;` 的每一项都是定义位。
        let mut list = target;
        loop {
            let wlen = list.find(|c: char| !(c.is_alphanumeric() || c == '_' || c >= '\u{80}')).unwrap_or(list.len());
            if wlen == 0 { break; }
            if list.get(..wlen).is_some_and(|w| w.eq_ignore_ascii_case(name))
                && list[wlen..].trim_start().starts_with(['=', ';', ',']) {
                return true;
            }
            let Some(comma) = list.find(',') else { break };
            list = list[comma + 1..].trim_start();
        }
    }
    let trimmed = masked_line.trim();
    // define('NAME', …) 形式的常量定义（大小写不敏感；允许 `define ( …` 的空格）。
    // define 词必须出现在掩码行上（真代码位）——字符串里的 "define('X', 1)" 不算；
    // 名字在掩码行里已被掩掉，从原文同偏移取回。`\define` 的前导反斜杠允许
    // （find_word 把 `\` 算词字符会漏配，这里手写边界）。
    let lowered = trimmed.to_ascii_lowercase();
    let lbytes = lowered.as_bytes();
    let mut define_at = None;
    let mut search = 0usize;
    while let Some(pos) = lowered[search..].find("define") {
        let at = search + pos;
        search = at + "define".len();
        let before_ok = at == 0 || {
            let b = lbytes[at - 1];
            !(b.is_ascii_alphanumeric() || b == b'_' || b >= 128) && b != b'>' && b != b':'
        };
        let end = at + "define".len();
        let after_ok = lbytes.get(end).is_none_or(|b| !(b.is_ascii_alphanumeric() || *b == b'_' || *b >= 128));
        if before_ok && after_ok {
            define_at = Some(at);
            break;
        }
    }
    if let Some(at) = define_at {
        // 掩码只把内容字节换成空格，行首空白不变——trimmed 与 raw_trimmed 逐字节对齐。
        let raw_trimmed = raw_line.trim();
        let after = raw_trimmed.get(at + "define".len()..).unwrap_or("").trim_start();
        if let Some(rest) = after.strip_prefix('(') {
            let arg = rest.trim_start();
            if let Some(quote) = arg.chars().next().filter(|c| *c == '\'' || *c == '"')
                && let Some(end) = arg[1..].find(quote)
                    && arg[1..1 + end].eq_ignore_ascii_case(name) { return true; }
        }
    }
    for kind in CLASS_KINDS {
        if let Some(after) = strip_kw(rest, kind)
            && word_starts_with(after.trim_start(), name) { return true; }
    }
    // 枚举 case 项（PHP 8.1+）：case NAME; / case NAME = 'v';（switch 的 `case X:` 不算）。
    if let Some(after) = strip_kw(rest, "case") {
        let target = after.trim_start();
        if word_starts_with(target, name) && target[name.len()..].trim_start().starts_with(['=', ';']) { return true; }
    }
    let dollar = format!("${name}");
    if let Some(at) = find_word(trimmed, &dollar, trimmed.len()) {
        let after = trimmed[at + dollar.len()..].trim_start();
        // 变量赋值：$name = …（排除 == 比较与 => 键值对）。
        if after.starts_with('=') && !after.starts_with("==") && !after.starts_with("=>") {
            return true;
        }
        // 属性与签名参数：[修饰符][类型] $name。
        let first = trimmed.split_whitespace().next().unwrap_or("");
        let is_statement = matches!(first, "return" | "echo" | "throw" | "print" | "case" | "new" | "yield"
            | "global" | "if" | "while" | "switch" | "foreach" | "for" | "do" | "unset" | "isset" | "empty");
        if !is_statement {
            let head = word_before(trimmed, at);
            let type_like = head.is_some_and(|w| {
                let w = w.trim_start_matches('?');
                w.chars().all(|c| c.is_alphanumeric() || matches!(c, '\\' | '_' | '|' | '<' | '>' | ','))
            });
            if type_like { return true; }
        }
    }
    false
}

fn word_before(text: &str, at: usize) -> Option<&str> {
    let before = text.get(..at)?.trim_end();
    let start = before.rfind(|c: char| !(c.is_alphanumeric() || matches!(c, '\\' | '_' | '?' | '|' | '<' | '>' | ',')))
        .map(|i| i + 1)
        .unwrap_or(0);
    before.get(start..).filter(|w| !w.is_empty())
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

/// `#[\Deprecated]` / `#[Deprecated(…)]` 属性行 → 消息（无消息为空串）；非该属性返回 `None`。
fn deprecated_attribute(line: &str) -> Option<String> {
    let inner = line.trim().strip_prefix("#[")?.strip_suffix(']')?.trim();
    let inner = inner.trim_start_matches('\\').trim_start();
    let after = inner.strip_prefix("Deprecated")?;
    // 名字必须在此结束：`#[DeprecatedHandler]` 之类不算。
    if !after.is_empty() && !after.starts_with('(') && !after.starts_with(char::is_whitespace) {
        return None;
    }
    Some(first_quoted(after))
}

/// 括号参数里的第一个引号串（`message: "…"` 或位置参数 `"…"`），没有则空串。
fn first_quoted(after: &str) -> String {
    for quote in ['"', '\''] {
        if let Some(start) = after.find(quote) {
            let rest = &after[start + quote.len_utf8()..];
            if let Some(end) = rest.find(quote) {
                return rest[..end].to_string();
            }
        }
    }
    String::new()
}

/// 签名行上方的弃用信息：`#[\Deprecated]` 属性优先，其次 docblock 的 `@deprecated` 行。
fn deprecated_above(lines: &[&str], index: usize, doc: &Option<DocComment>) -> Option<String> {
    let mut i = index;
    while i > 0 {
        let previous = lines[i - 1].trim();
        if previous.is_empty() {
            i -= 1;
            continue;
        }
        if let Some(message) = deprecated_attribute(previous) {
            return Some(message);
        }
        if previous.starts_with("#[") {
            i -= 1;
            continue;
        }
        break;
    }
    let extra = &doc.as_ref()?.extra;
    let line = extra.iter().find(|line| line.trim().to_ascii_lowercase().starts_with("@deprecated"))?;
    Some(line.trim()["@deprecated".len()..].trim().to_string())
}

/// 提取 `name` 的第一条定义（签名行 + 紧邻 docblock）。
/// 结构匹配在掩码文本上进行——字符串/注释里的假定义不算——签名从原文取。
pub fn extract_definition(source: &str, name: &str) -> Option<Definition> {
    if name.is_empty() || name.len() > 128 { return None; }
    let masked = crate::parse::decl_scan::mask_comments_and_strings(source);
    extract_definition_masked(source, &masked, name)
}

/// 同 [`extract_definition`]，但掩码文本由调用方提供——同一文本在一次请求里被
/// 逐调用点查询时（行内提示/签名帮助），全文掩码只应算一遍。
pub fn extract_definition_masked(source: &str, masked: &str, name: &str) -> Option<Definition> {
    if name.is_empty() || name.len() > 128 { return None; }
    let lines: Vec<&str> = source.lines().collect();
    let masked_lines: Vec<&str> = masked.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        let mline = masked_lines.get(index).copied().unwrap_or(line);
        if !is_definition_line(mline, line, name) { continue; }
        return Some(build_definition(&lines, index, line));
    }
    None
}

/// 在已知名字位置（字节偏移）处提取定义：签名 = 名字所在的整行，
/// docblock = 该行上方紧邻的块。供声明扫描（decl_scan）已精确定位的调用方——
/// 不做全文模糊匹配，没有窗口截断从字符串中间开始的错位问题。
/// `name_start` 允许指向声明起点而非名字起点：只要该行含名字即采信。
pub fn extract_definition_at(source: &str, name_start: usize, name_len: usize) -> Option<Definition> {
    if name_len == 0 || name_start >= source.len() { return None; }
    let name = source.get(name_start..name_start.saturating_add(name_len).min(source.len()))?;
    let line_start = source[..name_start].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let line_end = source[name_start..].find('\n').map(|p| name_start + p).unwrap_or(source.len());
    let line = source.get(line_start..line_end)?.trim_end_matches('\r');
    if !line.contains(name) { return None; }
    let lines: Vec<&str> = source.lines().collect();
    let line_index = source[..line_start].matches('\n').count();
    Some(build_definition(&lines, line_index, line))
}

fn build_definition(lines: &[&str], index: usize, line: &str) -> Definition {
    let signature = line.trim().trim_end_matches('{').trim_end().to_string();
    let doc = docblock_lines(lines, index).map(|raw| parse_docblock(&raw));
    let deprecated = deprecated_above(lines, index, &doc);
    Definition { signature, doc, deprecated }
}

/// 按语言提取定义：PHP 走结构化解析；其他语言原样输出注释（不翻译、不解析标签）。
pub fn extract_definition_for(source: &str, name: &str, language: &str) -> Option<Definition> {
    if language == "php" { return extract_definition(source, name); }
    if name.is_empty() || name.len() > 128 { return None; }
    let lines: Vec<&str> = source.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        if !is_generic_definition(line, name) { continue; }
        let signature = line.trim().trim_end_matches('{').trim_end().to_string();
        let doc = generic_doc(&lines, index, language).map(|text| raw_doc(&text));
        return Some(Definition { signature, doc, deprecated: None });
    }
    None
}

/// 同 [`extract_definition_for`]，PHP 路径的掩码文本由调用方提供（见
/// [`extract_definition_masked`]）；其他语言忽略 `masked`。
pub fn extract_definition_for_masked(source: &str, masked: &str, name: &str, language: &str) -> Option<Definition> {
    if language == "php" { return extract_definition_masked(source, masked, name); }
    extract_definition_for(source, name, language)
}

/// 通用定义行：语言关键字前缀，或 `name(` 且行内有声明关键字 / `=>` / `=`。
fn is_generic_definition(line: &str, name: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with('*') { return false; }
    for prefix in ["async def ", "def ", "class ", "struct ", "enum ", "trait ", "interface "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let rest = rest.trim_start();
            if word_starts_with(rest, name)
                && (rest[name.len()..].trim_start().starts_with('(')
                    || rest[name.len()..].trim_start().starts_with(':')
                    || rest[name.len()..].trim_start().is_empty()
                    || prefix != "class " && prefix != "struct " && prefix != "enum "
                        && prefix != "trait " && prefix != "interface ") {
                return true;
            }
        }
    }
    if let Some(rest) = trimmed.strip_prefix("fn ") {
        let rest = rest.trim_start();
        if word_starts_with(rest, name) && rest[name.len()..].trim_start().starts_with('(') { return true; }
    }
    if let Some(at) = find_word(trimmed, "fn", trimmed.len()) {
        let rest = trimmed[at + 2..].trim_start();
        if word_starts_with(rest, name) && rest[name.len()..].trim_start().starts_with('(') { return true; }
    }
    if let Some(after) = trimmed.strip_prefix("func ") {
        let after = after.trim_start();
        let after = match after.find(')') {
            Some(paren) if after.starts_with('(') => after[paren + 1..].trim_start(),
            _ => after,
        };
        if word_starts_with(after, name) && after[name.len()..].trim_start().starts_with('(') { return true; }
    }
    // 通用兜底：name 后跟 (，且行内含声明关键字或 => / = 赋值，排除 if/while 调用。
    let Some(at) = find_word(trimmed, name, trimmed.len()) else { return false; };
    let after_name = trimmed[at + name.len()..].trim_start();
    // 常量/变量声明：const|let|var name = / :（无括号）。
    if !trimmed.contains('(') {
        // 赋值定义：name = …（排除 == 与 =>）。
        if after_name.starts_with('=') && !after_name.starts_with("==") && !after_name.starts_with("=>") {
            return true;
        }
        if after_name.starts_with(':') || after_name.is_empty() {
            let before = &trimmed[..at];
            if ["const", "let", "var", "static", "final", "public", "private", "protected", "readonly"]
                .iter().any(|keyword| find_word(before, keyword, before.len()).is_some()) {
                return true;
            }
        }
    } else if after_name.starts_with(':') {
        // 签名参数：name: Type（TS/Python），排除对象字面量 name: 1。
        let kind = after_name.strip_prefix(':').unwrap_or(after_name).trim_start();
        if kind.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '?' || c == '\\' || c == '{') {
            return true;
        }
    }
    if !after_name.starts_with('(') { return false; }
    if trimmed.split(['(', ';']).next().unwrap_or("").split_whitespace().next().is_some_and(|w| {
        matches!(w, "if" | "while" | "for" | "switch" | "return" | "echo" | "print" | "match")
    }) {
        return false;
    }
    ["function", "const", "let", "var", "void", "public", "private", "protected", "static", "final", "async", "export", "type"]
        .iter().any(|keyword| find_word(trimmed, keyword, trimmed.len()).is_some())
        || trimmed.contains("=>") || trimmed.contains('=')
}

/// 定义行附近的注释：上方块/行注释，Python 额外取函数体内的 docstring。原样返回行。
fn generic_doc(lines: &[&str], index: usize, language: &str) -> Option<Vec<String>> {
    if language == "python"
        && let Some(text) = python_docstring(lines, index) { return Some(text); }
    let mut collected: Vec<String> = Vec::new();
    let mut i = index;
    while i > 0 {
        let previous = lines[i - 1].trim();
        if previous.is_empty() {
            if collected.is_empty() { i -= 1; continue; }
            break;
        }
        if previous.ends_with("*/") {
            let mut block = vec![];
            let mut j = i - 1;
            loop {
                let current = lines[j].trim();
                block.push(clean_doc_line(current));
                if current.contains("/*") { break; }
                if j == 0 { break; }
                j -= 1;
            }
            block.reverse();
            return block.iter().any(|l| !l.is_empty()).then_some(block);
        }
        let mut matched = false;
        for prefix in ["/**", "///", "//", "#", "--", "*"] {
            if let Some(rest) = previous.strip_prefix(prefix) {
                collected.push(rest.trim().to_string());
                matched = true;
                break;
            }
        }
        if !matched { break; }
        i -= 1;
    }
    collected.reverse();
    (!collected.is_empty()).then_some(collected)
}

/// Python docstring：越过签名的 `:` 后，取函数体第一条语句的三引号字符串。
fn python_docstring(lines: &[&str], index: usize) -> Option<Vec<String>> {
    let mut depth: i32 = 0;
    let mut opened = false;
    let mut i = index;
    while i < lines.len() && i < index + 40 {
        for ch in lines[i].chars() {
            if ch == '(' { depth += 1; opened = true; }
            else if ch == ')' { depth -= 1; }
        }
        i += 1;
        if opened && depth <= 0 { break; }
    }
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.is_empty() { i += 1; continue; }
        for quote in ["\"\"\"", "'''"] {
            if let Some(rest) = trimmed.strip_prefix(quote) {
                let mut text = rest.to_string();
                if let Some(end) = text.find(quote) {
                    let head = text[..end].trim().to_string();
                    return (!head.is_empty()).then_some(head.lines().map(str::to_string).collect());
                }
                i += 1;
                while i < lines.len() {
                    let current = lines[i].trim_end();
                    if let Some(end) = current.find(quote) {
                        text.push('\n');
                        text.push_str(&current[..end]);
                        return Some(text.trim().lines().map(|l| l.trim().to_string()).collect());
                    }
                    text.push('\n');
                    text.push_str(current);
                    i += 1;
                }
                return Some(text.trim().lines().map(|l| l.trim().to_string()).collect());
            }
        }
        break;
    }
    None
}

/// 原样注释 → 卡片摘要：首行作标题，其余行保留换行（Markdown 硬换行）。
fn raw_doc(lines: &[String]) -> DocComment {
    let cleaned: Vec<String> = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).map(|l| l.to_string()).collect();
    let mut iter = cleaned.into_iter();
    let first = iter.next().unwrap_or_default();
    let rest: Vec<String> = iter.collect();
    let summary = if rest.is_empty() { first } else { format!("{first}\n\n{}", rest.join("  \n")) };
    DocComment { summary, params: Vec::new(), returns: None, extra: Vec::new() }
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

    #[test]
    fn extracts_python_docstring_as_is() {
        let source = "def send_code(to):\n    \"\"\"发送验证码。\n\n    :param to: 目标邮箱\n    \"\"\"\n    pass\n";
        let def = extract_definition_for(source, "send_code", "python").unwrap();
        assert_eq!(def.signature, "def send_code(to):");
        let doc = def.doc.unwrap();
        assert!(doc.summary.starts_with("发送验证码。"));
        assert!(doc.summary.contains(":param to: 目标邮箱"));
        assert!(doc.params.is_empty(), "原样输出，不解析标签");
    }

    #[test]
    fn extracts_javascript_jsdoc_as_is() {
        let source = "/**\n * 发送验证码。\n * @param {string} to 目标邮箱\n */\nexport function sendCode(to) {\n}\n";
        let def = extract_definition_for(source, "sendCode", "javascript").unwrap();
        assert_eq!(def.signature, "export function sendCode(to)");
        let doc = def.doc.unwrap();
        assert!(doc.summary.starts_with("发送验证码。"));
        assert!(doc.summary.contains("@param {string} to 目标邮箱"));
    }



    #[test]
    fn extracts_define_assignments_and_params() {
        let source = "<?php\n/** 调试开关 */\ndefine('APP_DEBUG', true);\nfunction f(Request $user) {\n    $result = compute();\n}\n";
        let debug = extract_definition(source, "APP_DEBUG").unwrap();
        assert_eq!(debug.signature, "define('APP_DEBUG', true);");
        assert!(debug.doc.unwrap().summary.contains("调试开关"));
        let user = extract_definition(source, "user").unwrap();
        assert!(user.signature.contains("function f(Request $user)"), "签名参数也应识别: {}", user.signature);
        let result = extract_definition(source, "result").unwrap();
        assert_eq!(result.signature, "$result = compute();");
    }

    #[test]
    fn extracts_plain_assignments_in_other_languages() {
        let source = "# 最大重试次数\nMAX_RETRIES = 3\ndef f(x: Request):\n    pass\n";
        let max = extract_definition_for(source, "MAX_RETRIES", "python").unwrap();
        assert!(max.doc.unwrap().summary.starts_with("最大重试次数"));
        let x = extract_definition_for(source, "x", "python").unwrap();
        assert_eq!(x.signature, "def f(x: Request):");
    }
    #[test]
    fn extracts_constants_and_properties() {
        let source = "<?php\nclass CodeModel {\n    /** 成功码 */\n    public const SUCCESS = 200;\n    protected string $token = '';\n}\nconst GLOBAL_FLAG = 1;\n";
        let success = extract_definition(source, "SUCCESS").unwrap();
        assert_eq!(success.signature, "public const SUCCESS = 200;");
        assert!(success.doc.unwrap().summary.contains("成功码"));
        let token = extract_definition(source, "token").unwrap();
        assert_eq!(token.signature, "protected string $token = '';");
        let global = extract_definition(source, "GLOBAL_FLAG").unwrap();
        assert_eq!(global.signature, "const GLOBAL_FLAG = 1;");
    }

    #[test]
    fn extracts_javascript_const() {
        let source = "// 最大重试\nexport const MAX_RETRIES = 3;\n";
        let def = extract_definition_for(source, "MAX_RETRIES", "javascript").unwrap();
        assert_eq!(def.signature, "export const MAX_RETRIES = 3;");
        assert!(def.doc.unwrap().summary.starts_with("最大重试"));
    }
    #[test]
    fn extracts_go_and_rust_comments() {
        let go = "// SendCode 发送验证码。\n// 第二行说明。\nfunc SendCode(to string) error {\n\treturn nil\n}\n";
        let def = extract_definition_for(go, "SendCode", "go").unwrap();
        assert_eq!(def.signature, "func SendCode(to string) error");
        let doc = def.doc.unwrap();
        assert!(doc.summary.starts_with("SendCode 发送验证码。"));
        assert!(doc.summary.contains("第二行说明。"));

        let rust = "/// 发送验证码。\npub fn send_code(to: &str) -> Result<(), Error> {\n    Ok(())\n}\n";
        let def = extract_definition_for(rust, "send_code", "rust").unwrap();
        assert_eq!(def.signature, "pub fn send_code(to: &str) -> Result<(), Error>");
        assert!(def.doc.unwrap().summary.starts_with("发送验证码。"));
    }

    #[test]
    fn extracts_typed_const_signature() {
        let source = "<?php\nclass Config {\n    /** 最大尺寸 */\n    const int MAX_SIZE = 100;\n    public const string NAME = 'test';\n}\n";
        let max = extract_definition(source, "MAX_SIZE").unwrap();
        assert_eq!(max.signature, "const int MAX_SIZE = 100;");
        assert!(max.doc.unwrap().summary.contains("最大尺寸"));
        let name = extract_definition(source, "NAME").unwrap();
        assert_eq!(name.signature, "public const string NAME = 'test';");
    }

    #[test]
    fn extracts_multi_const_comma_list_second_name() {
        let source = "<?php\nconst A = 1, B = 2, C = 3;\n";
        let b = extract_definition(source, "B").unwrap();
        assert!(b.signature.contains("B = 2"), "{}", b.signature);
    }

    #[test]
    fn extracts_enum_case_signature() {
        let source = "<?php\nenum Status: string {\n    /** 激活状态 */\n    case Active = 'active';\n    case Inactive;\n}\n";
        let active = extract_definition(source, "Active").unwrap();
        assert_eq!(active.signature, "case Active = 'active';");
        assert!(active.doc.unwrap().summary.contains("激活状态"));
        let inactive = extract_definition(source, "Inactive").unwrap();
        assert_eq!(inactive.signature, "case Inactive;");
    }

    #[test]
    fn switch_case_label_not_extracted_as_definition() {
        // 对抗：switch 的 case 标签不是 FOO 的定义
        let source = "<?php\nswitch ($x) {\n    case FOO: break;\n}\n";
        assert!(extract_definition(source, "FOO").is_none());
    }

    #[test]
    fn extracts_define_uppercase_and_spaced() {
        let source = "<?php\nDEFINE('APP_DEBUG', true);\ndefine ('SITE_NAME', 'qolai');\n\\define('GLOBAL_ONE', 1);\n";
        assert!(extract_definition(source, "APP_DEBUG").is_some());
        assert!(extract_definition(source, "SITE_NAME").is_some());
        let global = extract_definition(source, "GLOBAL_ONE").expect("\\define 应识别");
        assert!(global.signature.contains("GLOBAL_ONE"), "{}", global.signature);
    }

    #[test]
    fn define_in_string_not_extracted() {
        // 对抗：字符串里的 define('X', 1) 不是定义
        let source = "<?php\n$s = \"define('FAKE_CONST', 1)\";\n";
        assert!(extract_definition(source, "FAKE_CONST").is_none());
    }

    #[test]
    fn enum_case_in_string_not_extracted() {
        let source = "<?php\n$s = \"case FAKE_CASE;\";\n";
        assert!(extract_definition(source, "FAKE_CASE").is_none());
    }

    #[test]
    fn extract_definition_at_uses_exact_position() {
        let source = "<?php\n\n/** 发送验证码 */\nfunction sendCode(string $to): void\n{\n}\n";
        let at = source.find("sendCode").unwrap();
        let def = extract_definition_at(source, at, "sendCode".len()).unwrap();
        assert_eq!(def.signature, "function sendCode(string $to): void");
        assert_eq!(def.doc.unwrap().summary, "发送验证码");
    }

    #[test]
    fn extract_definition_at_define_and_enum_case() {
        let source = "<?php\n/** 调试开关 */\ndefine('APP_DEBUG', true);\n/** 激活 */\n    case Active = 'active';\n";
        let at = source.find("APP_DEBUG").unwrap();
        let def = extract_definition_at(source, at, "APP_DEBUG".len()).unwrap();
        assert_eq!(def.signature, "define('APP_DEBUG', true);");
        assert_eq!(def.doc.unwrap().summary, "调试开关");
        let at = source.find("Active").unwrap();
        let def = extract_definition_at(source, at, "Active".len()).unwrap();
        assert_eq!(def.signature, "case Active = 'active';");
    }

    #[test]
    fn extract_definition_at_accepts_decl_start_hint() {
        // 偏移指向声明起点而非名字起点：行内含名字即采信
        let source = "<?php\npublic function index(): string\n{\n}\n";
        let at = source.find("public").unwrap();
        let def = extract_definition_at(source, at, "index".len()).unwrap();
        assert_eq!(def.signature, "public function index(): string");
    }

    #[test]
    fn extract_definition_at_rejects_wrong_line_and_bad_offset() {
        let source = "<?php\nfunction f() {}\n";
        assert!(extract_definition_at(source, 0, 8).is_none(), "偏移落在别的行且行内无名字应拒绝");
        assert!(extract_definition_at(source, source.len() + 1, 3).is_none(), "越界偏移应拒绝");
        assert!(extract_definition_at(source, 5, 0).is_none(), "零长度应拒绝");
    }

    #[test]
    fn deprecated_attribute_and_docblock_are_detected() {
        let source = "<?php\n/**\n * 发验证码。\n * @deprecated 用 newSend()\n */\nfunction legacySend() {}\n";
        let def = extract_definition(source, "legacySend").unwrap();
        assert_eq!(def.deprecated.as_deref(), Some("用 newSend()"));

        let source = "<?php\n#[\\Deprecated(\"改用 send2()\")]\nfunction oldSend() {}\n";
        let def = extract_definition(source, "oldSend").unwrap();
        assert_eq!(def.deprecated.as_deref(), Some("改用 send2()"));

        let source = "<?php\n#[\\Deprecated]\nfunction bareOld() {}\n";
        let def = extract_definition(source, "bareOld").unwrap();
        assert_eq!(def.deprecated.as_deref(), Some(""), "无消息属性应为空串");

        let source = "<?php\nfunction freshFn() {}\n";
        assert!(extract_definition(source, "freshFn").unwrap().deprecated.is_none());
    }

    #[test]
    fn deprecated_attribute_precedes_docblock_and_ignores_other_attributes() {
        let source = "<?php\n/**\n * @deprecated 文档块说的\n */\n#[\\Deprecated(message: \"属性说的\")]\n#[Other]\nfunction oldSend() {}\n";
        let def = extract_definition(source, "oldSend").unwrap();
        assert_eq!(def.deprecated.as_deref(), Some("属性说的"), "属性优先于 docblock");

        let source = "<?php\n#[DeprecatedHandler]\nfunction notDeprecated() {}\n";
        let def = extract_definition(source, "notDeprecated").unwrap();
        assert!(def.deprecated.is_none(), "名字前缀相同的其他属性不算弃用");
    }
}
