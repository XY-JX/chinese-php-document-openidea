#![allow(clippy::indexing_slicing)] // 手写字节游标/行索引：越界由扫描器与有界循环排除（豁免政策见 lib.rs）
//! 管理项目 `.openidea/settings.toml` 中 PHP 语言服务器的 `features` 覆盖：
//! 开关打开时从列表中去掉 `hover`（隐藏系统悬浮），关闭时只撤回本插件写入的行。
//! 改写以「完整 TOML 值/表」为单位：多行数组整体替换并在注释中备份，写入前校验结果合法。

pub const PHP_SERVERS: &[&str] = &["intelephense", "phpantom", "phpactor", "phoxite", "devsense-php-ls"];

/// 除 `hover` 外的全部语言服务器功能（OpenIDEA caps.rs 的权威列表）。
pub const FEATURES_WITHOUT_HOVER: &[&str] = &[
    "completion", "inline-completion", "signature-help",
    "definition", "declaration", "type-definition", "implementation", "references",
    "document-highlight", "document-symbol", "workspace-symbol",
    "code-action", "code-lens", "rename", "formatting",
    "inlay-hint", "semantic-tokens", "document-link",
    "call-hierarchy", "type-hierarchy", "folding-range", "selection-range", "diagnostics",
];

const MARKER: &str = "# local.chinese-php-document:hide-lsp-hover";
const BACKUP_PREFIX: &str = "# local.chinese-php-document:prev-features ";
const BACKUP_PREFIX_PIPE: &str = "# local.chinese-php-document:prev-features | ";

fn features_line() -> String {
    let items = FEATURES_WITHOUT_HOVER.iter().map(|f| format!("\"{f}\"")).collect::<Vec<_>>().join(", ");
    format!("features = [{items}] {MARKER}")
}

fn is_header(line: &str) -> bool {
    line.trim_start().starts_with('[')
}

/// 表头的规范化键：`[languageServers."intelephense"]` → `languageServers.intelephense`。
/// 表头/键的规范化名：剥引号与空白后 `[languageServers . "intelephense"]`
/// 与 `[languageServers.intelephense]` 等价。
fn normalize_key(inner: &str) -> String {
    inner.chars().filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'').collect()
}

fn header_key(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if !trimmed.starts_with('[') { return None; }
    let close = trimmed.find(']')?;
    Some(normalize_key(&trimmed[1..close]))
}

/// 行是否为 `features` 键（含 `"features"` / `'features'` 等价引号键）。
fn is_features_key(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.starts_with('#') { return false; }
    let Some(eq) = trimmed.find('=') else { return false; };
    normalize_key(trimmed[..eq].trim()) == "features"
}

/// 检测无法安全改写的 languageServers 布局（点号键、行内表、表数组）。
/// 命中时返回说明；调用方应保持原文件不变。
fn detect_unsupported(lines: &[String]) -> Option<String> {
    let mut depth = 0i32;
    let mut in_str: Option<(char, bool)> = None;
    let mut section = String::new();
    for line in lines {
        let trimmed = line.trim();
        let bare = trimmed.split('#').next().unwrap_or("").trim();
        if depth == 0 && in_str.is_none() {
            if let Some(key) = header_key(line) {
                if trimmed.starts_with("[[") && key.contains("languageServers") {
                    return Some("languageServers 使用了表数组（[[…]]）布局".into());
                }
                section = key;
            } else if !bare.is_empty() && !bare.starts_with('[') {
                let eq = bare.find('=').unwrap_or(bare.len());
                let key = normalize_key(bare[..eq].trim());
                if key == "languageServers" || key.starts_with("languageServers.")
                    || (section == "languageServers"
                        && PHP_SERVERS.iter().any(|s| key == *s || key.starts_with(&format!("{s}.")))) {
                    return Some(format!("languageServers 使用了点号键或行内表布局（{bare}）"));
                }
            }
        }
        // 更新字符串/括号状态（支持三引号多行字符串）。
        let chars: Vec<char> = line.chars().collect();
        let mut j = 0;
        while j < chars.len() {
            let c = chars[j];
            if let Some((quote, triple)) = in_str {
                if triple {
                    if c == quote && chars.get(j + 1) == Some(&quote) && chars.get(j + 2) == Some(&quote) {
                        in_str = None;
                        j += 3;
                        continue;
                    }
                    j += 1;
                    continue;
                }
                if c == '\\' && quote == '"' { j += 2; continue; }
                if c == quote { in_str = None; }
                j += 1;
                continue;
            }
            match c {
                '#' => break,
                '"' | '\'' => {
                    let triple = chars.get(j + 1) == Some(&c) && chars.get(j + 2) == Some(&c);
                    in_str = Some((c, triple));
                    j += if triple { 3 } else { 1 };
                }
                '[' | '{' => { depth += 1; j += 1; }
                ']' | '}' => { depth -= 1; j += 1; }
                _ => j += 1,
            }
        }
    }
    None
}

/// 每行行首是否处于多行值（数组续行、多行字符串）内部：这类行不是表头/键，禁止改写。
fn continuation_flags<'a, I: IntoIterator<Item = &'a str>>(lines: I) -> Vec<bool> {
    let mut flags = Vec::new();
    let mut in_str: Option<(char, bool)> = None;
    let mut depth = 0i32;
    for line in lines {
        flags.push(in_str.is_some() || depth > 0);
        let chars: Vec<char> = line.chars().collect();
        let mut j = 0;
        while j < chars.len() {
            let c = chars[j];
            if let Some((quote, triple)) = in_str {
                if triple {
                    if c == quote && chars.get(j + 1) == Some(&quote) && chars.get(j + 2) == Some(&quote) {
                        in_str = None;
                        j += 3;
                    } else {
                        j += 1;
                    }
                    continue;
                }
                if c == '\\' && quote == '"' { j += 2; continue; }
                if c == quote { in_str = None; }
                j += 1;
                continue;
            }
            match c {
                '#' => break,
                '"' | '\'' => {
                    let triple = chars.get(j + 1) == Some(&c) && chars.get(j + 2) == Some(&c);
                    in_str = Some((c, triple));
                    j += if triple { 3 } else { 1 };
                }
                '[' | '{' => { depth += 1; j += 1; }
                ']' | '}' => { depth -= 1; j += 1; }
                _ => j += 1,
            }
        }
    }
    flags
}

fn section_bounds(lines: &[&str], name: &str) -> Option<(usize, usize)> {
    let want = format!("languageServers.{name}");
    let flags = continuation_flags(lines.iter().copied());
    let mut start = None;
    for (i, line) in lines.iter().enumerate() {
        if flags[i] { continue; }
        let trimmed = line.trim();
        match start {
            None => {
                if header_key(trimmed).as_deref() == Some(want.as_str()) { start = Some(i); }
            }
            Some(begin) => {
                if is_header(trimmed) { return Some((begin, i)); }
            }
        }
    }
    start.map(|s| (s, lines.len()))
}

/// `key = value` 语句的完整值跨行范围，返回结束行下标（数组/行内表整块计一个值）。
/// 值为空或未闭合（畸形输入）时返回 None，调用方必须放弃改写而不是吞掉后文。
fn value_span_end(lines: &[String], start: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut in_str: Option<(char, bool)> = None;
    let mut begun = false;
    for (i, line) in lines.iter().enumerate().skip(start) {
        let chars: Vec<char> = line.chars().collect();
        let mut j = 0;
        if i == start
            && let Some(eq) = line.find('=') { j = line[..eq].chars().count() + 1; }
        while j < chars.len() {
            let c = chars[j];
            if let Some((quote, triple)) = in_str {
                if triple {
                    if c == quote && chars.get(j + 1) == Some(&quote) && chars.get(j + 2) == Some(&quote) {
                        in_str = None;
                        j += 3;
                    } else {
                        j += 1;
                    }
                    continue;
                }
                if c == '\\' && quote == '"' { j += 2; continue; }
                if c == quote { in_str = None; }
                j += 1;
                continue;
            }
            match c {
                '#' => break,
                '"' | '\'' => {
                    let triple = chars.get(j + 1) == Some(&c) && chars.get(j + 2) == Some(&c);
                    in_str = Some((c, triple));
                    begun = true;
                    j += if triple { 3 } else { 1 };
                }
                '[' | '{' => { depth += 1; begun = true; j += 1; }
                ']' | '}' => { depth -= 1; begun = true; j += 1; }
                c if c.is_whitespace() => j += 1,
                _ => { begun = true; j += 1; }
            }
        }
        if begun && depth <= 0 && in_str.is_none() { return Some(i); }
        // 值必须在同一行开始（TOML 规则）；空值视为畸形，不得吞掉后文。
        if i == start && !begun { return None; }
    }
    None
}

/// 写入前用真正的 TOML 解析器校验完整输出：重复键/表（含引号与空白等价形）、
/// 语法错误（悬挂续行等）都会被拒绝，调用方不得写入非法结果。
pub fn validate_toml(text: &str) -> Result<(), String> {
    toml::from_str::<toml::Value>(text).map(|_| ()).map_err(|error| error.to_string())
}
fn upsert(lines: &mut Vec<String>, name: &str) -> Result<bool, String> {
    let snapshot: Vec<&str> = lines.iter().map(String::as_str).collect();
    let flags = continuation_flags(snapshot.iter().copied());
    let mut changed = false;
    match section_bounds(&snapshot, name) {
        Some((start, end)) => {
            let mut handled = false;
            for i in (start + 1)..end {
                if flags[i] { continue; }
                let trimmed = lines[i].trim();
                if !is_features_key(&lines[i]) { continue; }
                let value_end = value_span_end(lines, i).ok_or_else(||
                    format!("{name} 的 features 值为空或未闭合，已保持原文件不变"))?;
                if trimmed.contains(MARKER) {
                    if value_end != i || lines[i] != features_line() {
                        lines.splice(i..=value_end, [features_line()]);
                        changed = true;
                    }
                } else {
                    let original: Vec<String> = lines[i..=value_end].to_vec();
                    let mut replacement: Vec<String> = original.iter()
                        .map(|l| format!("{BACKUP_PREFIX}| {l}"))
                        .collect();
                    replacement.push(features_line());
                    lines.splice(i..=value_end, replacement);
                    changed = true;
                }
                handled = true;
                break;
            }
            if !handled {
                let mut at = end;
                while at > start + 1 && lines[at - 1].trim().is_empty() { at -= 1; }
                lines.insert(at, features_line());
                changed = true;
            }
        }
        None => {
            if lines.iter().any(|l| {
                let bare = l.trim().split('#').next().unwrap_or("").trim();
                bare.starts_with(&format!("{name} ="))
            }) {
                return Err(format!(
                    "{name} 以行内表配置，请在 设置 › 语言和框架 › 语言服务器 中手动去掉 hover"
                ));
            }
            if !lines.is_empty() && !lines.last().is_some_and(|l| l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(format!("[languageServers.{name}] {MARKER}"));
            lines.push(features_line());
            changed = true;
        }
    }
    Ok(changed)
}

fn remove(lines: &mut Vec<String>, name: &str) -> bool {
    let mut changed = false;
    {
        let snapshot: Vec<&str> = lines.iter().map(String::as_str).collect();
        let flags = continuation_flags(snapshot.iter().copied());
        let Some((start, end)) = section_bounds(&snapshot, name) else { return false; };
        let mut i = start + 1;
        while i < end.min(lines.len()) {
            let trimmed = lines[i].trim();
            if !flags[i] && is_features_key(&lines[i]) && trimmed.contains(MARKER) {
                // 先收集并移除上方的备份注释（新格式逐行 | 前缀；兼容旧的单行格式）。
                let mut backup: Vec<String> = Vec::new();
                while i > start + 1 {
                    let previous = lines[i - 1].trim();
                    if let Some(rest) = previous.strip_prefix(BACKUP_PREFIX_PIPE) {
                        backup.insert(0, rest.to_string());
                        lines.remove(i - 1);
                        i -= 1;
                    } else if let Some(rest) = previous.strip_prefix(BACKUP_PREFIX) {
                        backup.insert(0, rest.to_string());
                        lines.remove(i - 1);
                        i -= 1;
                    } else {
                        break;
                    }
                }
                // 备份行移除后重新计算值跨度，用备份原文整块还原（无备份则整块删除）。
                let value_end = value_span_end(lines, i).unwrap_or(i);
                lines.splice(i..=value_end, backup);
                changed = true;
                break;
            }
            i += 1;
        }
    }
    // 本插件整节追加的空壳（节头带标记且节内只剩空行）一并撤掉，还原用户原文件。
    if changed {
        let snapshot: Vec<&str> = lines.iter().map(String::as_str).collect();
        if let Some((start, end)) = section_bounds(&snapshot, name)
            && lines[start].contains(MARKER)
                && lines[start + 1..end].iter().all(|line| line.trim().is_empty()) {
                let mut from = start;
                if from > 0 && lines[from - 1].trim().is_empty() { from -= 1; }
                lines.drain(from..end);
            }
    }
    changed
}

/// 按开关更新 settings.toml 文本；返回 (新文本, 是否变化)。写前校验，绝不产出非法 TOML。
pub fn apply_hide_lsp(toml: &str, hide: bool) -> Result<(String, bool), String> {
    let mut lines: Vec<String> = toml.lines().map(str::to_string).collect();
    if let Some(problem) = detect_unsupported(&lines) {
        return Err(format!("检测到不支持的设置布局（{problem}），已保持原文件不变；请在 设置 › 语言和框架 › 语言服务器 中手动调整 hover。"));
    }
    let mut changed = false;
    for server in PHP_SERVERS {
        changed |= if hide { upsert(&mut lines, server)? } else { remove(&mut lines, server) };
    }
    // 保留原文件的换行风格（CRLF/LF）。
    let eol = if toml.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = lines.join(eol);
    if !out.is_empty() && !out.ends_with(eol) { out.push_str(eol); }
    if changed {
        validate_toml(&out).map_err(|problem| format!("改写后的设置不合法，已放弃写入：{problem}"))?;
    }
    Ok((out, changed))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enable_on_empty_file_appends_all_servers() {
        let (out, changed) = apply_hide_lsp("", true).unwrap();
        assert!(changed);
        for server in PHP_SERVERS {
            assert!(out.contains(&format!("[languageServers.{server}]")));
        }
        assert!(out.contains(MARKER));
        assert!(!FEATURES_WITHOUT_HOVER.contains(&"hover"));
        validate_toml(&out).unwrap();
    }

    #[test]
    fn enable_inserts_into_existing_section_and_keeps_other_keys() {
        let input = "[languageServers.intelephense]\nenabled = true\n\n[editor]\nfontSize = 14\n";
        let (out, changed) = apply_hide_lsp(input, true).unwrap();
        assert!(changed);
        let intelephense = &out[..out.find("[editor]").unwrap()];
        assert!(intelephense.contains("enabled = true"));
        assert!(intelephense.contains(&features_line()));
        assert!(out.contains("fontSize = 14"));
    }

    #[test]
    fn enable_replaces_unmarked_features_with_backup_and_disable_restores() {
        let input = "[languageServers.intelephense]\nfeatures = [\"completion\", \"hover\"]\n";
        let (enabled, _) = apply_hide_lsp(input, true).unwrap();
        assert!(enabled.contains(BACKUP_PREFIX), "应备份用户原有 features");
        assert!(enabled.contains(&features_line()));
        validate_toml(&enabled).unwrap();
        let (disabled, changed) = apply_hide_lsp(&enabled, false).unwrap();
        assert!(changed);
        assert_eq!(disabled.trim(), input.trim());
    }

    #[test]
    fn disable_removes_only_our_lines() {
        let input = "[languageServers.intelephense]\n\n[editor]\nfontSize = 14\n";
        let (enabled, _) = apply_hide_lsp(input, true).unwrap();
        let (disabled, changed) = apply_hide_lsp(&enabled, false).unwrap();
        assert!(changed);
        assert!(!disabled.contains(MARKER));
        assert!(disabled.contains("fontSize = 14"));
        assert!(disabled.contains("[languageServers.intelephense]"));
    }

    #[test]
    fn idempotent_enable_reports_no_change() {
        let (once, _) = apply_hide_lsp("", true).unwrap();
        let (twice, changed) = apply_hide_lsp(&once, true).unwrap();
        assert!(!changed);
        assert_eq!(once, twice);
    }

    #[test]
    fn inline_table_conflict_is_reported() {
        let input = "[languageServers]\nintelephense = { enabled = true }\n";
        assert!(apply_hide_lsp(input, true).is_err());
    }

    #[test]
    fn enable_rewrites_multiline_features_value_whole() {
        let input = "[languageServers.intelephense]\nfeatures = [\n  \"completion\",\n  \"hover\",\n]\nenabled = true\n";
        let (enabled, changed) = apply_hide_lsp(input, true).unwrap();
        assert!(changed);
        validate_toml(&enabled).expect("改写后应是合法 TOML");
        assert!(!enabled.lines().any(|l| l.trim() == "\"hover\","), "不应残留裸数组续行");
        assert!(enabled.contains("completion"), "备份应保留用户原有 features");
        let (disabled, changed) = apply_hide_lsp(&enabled, false).unwrap();
        assert!(changed);
        assert_eq!(disabled.trim(), input.trim(), "关闭后应整块还原原文");
    }

    #[test]
    fn enable_updates_quoted_table_header_in_place() {
        let input = "[languageServers.\"intelephense\"]\nenabled = true\n\n[editor]\nfontSize = 17\n";
        let (enabled, _) = apply_hide_lsp(input, true).unwrap();
        validate_toml(&enabled).expect("引号表头就地更新，不得追加重复表");
        assert!(enabled.contains("fontSize = 17"), "无关设置必须保留");
        let (disabled, changed) = apply_hide_lsp(&enabled, false).unwrap();
        assert!(changed);
        assert_eq!(disabled.trim(), input.trim());
    }

    #[test]
    fn validator_catches_orphans_and_duplicate_tables() {
        let orphan = "# local.chinese-php-document:prev-features features = [\n\"completion\",\n]\nfeatures = [] # local.chinese-php-document:hide-lsp-hover\n";
        assert!(validate_toml(orphan).is_err(), "应识别被截断数组的悬挂续行");
        assert!(validate_toml("[a]\nx = 1\n[a]\ny = 2\n").is_err(), "应识别重复表");
        assert!(validate_toml("[languageServers.\"intelephense\"]\nx = 1\n[languageServers.intelephense]\ny = 2\n").is_err(), "引号与裸键视为同表");
        assert!(validate_toml("[a]\nfeatures = [\n \"x\",\n]\n[[b]]\nx = 1\n[[b]]\ny = 2\n").is_ok(), "多行数组与表数组合法");
    }

    #[test]
    fn disable_restores_old_single_line_backup_format() {
        let input = "[languageServers.intelephense]\n# local.chinese-php-document:prev-features features = [\"a\", \"hover\"]\nfeatures = [] # local.chinese-php-document:hide-lsp-hover\n";
        let (disabled, changed) = apply_hide_lsp(input, false).unwrap();
        assert!(changed);
        assert!(disabled.contains("features = [\"a\", \"hover\"]"), "旧单行备份也应可还原");
        assert!(!disabled.contains(MARKER));
    }

    #[test]
    fn enable_replaces_quoted_features_key_in_place() {
        let input = "[languageServers.intelephense]\n\"features\" = [\"completion\", \"hover\"]\n";
        let (enabled, changed) = apply_hide_lsp(input, true).unwrap();
        assert!(changed);
        validate_toml(&enabled).expect("引号键整值替换后必须合法");
        assert!(!enabled.lines().any(|l| l.trim().starts_with("\"features\"")), "引号键应被整行替换，不得追加同名键");
        let (disabled, changed) = apply_hide_lsp(&enabled, false).unwrap();
        assert!(changed);
        assert_eq!(disabled.trim(), input.trim(), "关闭后还原原始引号键写法");
    }

    #[test]
    fn enable_updates_spaced_dotted_header_in_place() {
        let input = "[languageServers . intelephense]\nfeatures = [\"hover\"]\n";
        let (enabled, _) = apply_hide_lsp(input, true).unwrap();
        validate_toml(&enabled).expect("空格点号表头就地更新，不得追加重复表");
        assert_eq!(enabled.matches("[languageServers").count(), PHP_SERVERS.len(), "只应有五个服务器表");
        let (disabled, changed) = apply_hide_lsp(&enabled, false).unwrap();
        assert!(changed);
        assert_eq!(disabled.trim(), input.trim());
    }

    #[test]
    fn unsupported_layouts_are_left_unchanged() {
        for input in [
            "languageServers.intelephense.features = [\"hover\"]\n[editor]\nfontSize = 17\n",
            "[[languageServers]]\nname = \"x\"\n",
            "[languageServers]\n\"intelephense\" = { enabled = true }\n",
        ] {
            assert!(apply_hide_lsp(input, true).is_err(), "应拒绝并保持原文件不变：{input}");
        }
    }

    #[test]
    fn validator_requires_real_parse_consistency() {
        assert!(validate_toml("[a]\nfeatures = [1]\n\"features\" = [2]\n").is_err(), "语义重复键");
        assert!(validate_toml("[a . b]\nx = 1\n[a.b]\ny = 2\n").is_err(), "空白点号等价重复表");
    }

    #[test]
    fn multiline_string_contents_are_not_treated_as_tables() {
        let input = "[editor]\nnote = \"\"\"\n[languageServers.intelephense]\n\"\"\"\nfontSize = 17\n";
        let (enabled, changed) = apply_hide_lsp(input, true).unwrap();
        assert!(changed, "真实表应正常追加");
        validate_toml(&enabled).unwrap();
        assert!(enabled.contains("[languageServers.intelephense]\n\"\"\""), "字符串内容不得被改写");
        assert!(enabled.contains("fontSize = 17"));
        assert!(enabled.trim_end().ends_with(&features_line()), "新表应追加在文件末尾");
    }

    #[test]
    fn crlf_files_keep_their_line_endings() {
        let input = "[languageServers.intelephense]\r\nfeatures = [\"hover\"]\r\n";
        let (enabled, _) = apply_hide_lsp(input, true).unwrap();
        assert!(enabled.contains("\r\n"), "CRLF 风格应保留");
        let (disabled, changed) = apply_hide_lsp(&enabled, false).unwrap();
        assert!(changed);
        assert_eq!(disabled.trim_end(), input.trim_end());
    }

    #[test]
    fn equivalent_toml_spellings_round_trip() {
        let headers = [
            "[languageServers.intelephense]",
            "[languageServers.\"intelephense\"]",
            "[languageServers.'intelephense']",
            "[languageServers . intelephense]",
            "[\"languageServers\".intelephense]",
            "[ languageServers . \"intelephense\" ]",
        ];
        let keys = [
            "features = [\"hover\"]",
            "\"features\" = [\"hover\"]",
            "'features' = [\"hover\"]",
            "features=[\"hover\"]",
        ];
        for header in headers {
            for key in keys {
                let input = format!("{header}\n{key}\n");
                let (enabled, changed) = apply_hide_lsp(&input, true)
                    .unwrap_or_else(|e| panic!("enable 失败：{input} => {e}"));
                assert!(changed, "未生效：{input}");
                validate_toml(&enabled).unwrap_or_else(|e| panic!("输出非法：{input} => {e}"));
                let (disabled, changed) = apply_hide_lsp(&enabled, false)
                    .unwrap_or_else(|e| panic!("disable 失败：{input} => {e}"));
                assert!(changed);
                assert_eq!(disabled.trim(), input.trim(), "往返不一致：{input}");
            }
        }
    }

    #[test]
    fn malformed_features_values_do_not_eat_the_file() {
        for input in [
            "[languageServers.intelephense]\nfeatures = \nfontSize = 17\n",
            "[languageServers.intelephense]\nfeatures = [\n  \"hover\",\nfontSize = 17\n",
        ] {
            assert!(apply_hide_lsp(input, true).is_err(), "畸形值必须拒绝改写：{input}");
        }
    }
}