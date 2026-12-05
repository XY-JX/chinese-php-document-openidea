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
fn header_key(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if !trimmed.starts_with('[') { return None; }
    let close = trimmed.find(']')?;
    Some(trimmed[1..close].replace(['"', '\''], ""))
}

fn section_bounds(lines: &[&str], name: &str) -> Option<(usize, usize)> {
    let want = format!("languageServers.{name}");
    let mut start = None;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if start.is_none() {
            if header_key(trimmed).as_deref() == Some(want.as_str()) { start = Some(i); }
        } else if is_header(trimmed) {
            return Some((start.unwrap(), i));
        }
    }
    start.map(|s| (s, lines.len()))
}

/// `key = value` 语句的完整值跨行范围，返回结束行下标（数组/行内表整块计一个值）。
fn value_span_end(lines: &[String], start: usize) -> usize {
    let mut depth = 0i32;
    let mut in_str: Option<char> = None;
    let mut begun = false;
    for (i, line) in lines.iter().enumerate().skip(start) {
        let chars: Vec<char> = line.chars().collect();
        let mut j = 0;
        if i == start {
            if let Some(eq) = line.find('=') { j = line[..eq].chars().count() + 1; }
        }
        while j < chars.len() {
            let c = chars[j];
            if let Some(quote) = in_str {
                if c == '\\' && quote == '"' { j += 2; continue; }
                if c == quote { in_str = None; }
                j += 1;
                continue;
            }
            match c {
                '#' => break,
                '"' | '\'' => { in_str = Some(c); begun = true; }
                '[' | '{' => { depth += 1; begun = true; }
                ']' | '}' => { depth -= 1; begun = true; }
                c if c.is_whitespace() => {}
                _ => begun = true,
            }
            j += 1;
        }
        if begun && depth <= 0 && in_str.is_none() { return i; }
    }
    lines.len().saturating_sub(1)
}

/// 写入前的最小 TOML 校验：重复表头、悬挂续行、括号/引号未闭合。返回错误描述。
pub fn validate_toml(text: &str) -> Result<(), String> {
    let mut tables = std::collections::HashSet::new();
    let mut depth = 0i32;
    let mut in_str: Option<char> = None;
    for (number, line) in text.lines().enumerate() {
        let at = number + 1;
        let trimmed = line.trim();
        if depth == 0 && in_str.is_none() {
            if trimmed.starts_with("[[") {
                // 表数组可重复出现，不做重复检查。
            } else if trimmed.starts_with('[') {
                let Some(key) = header_key(line) else {
                    return Err(format!("第 {at} 行表头缺少 ]"));
                };
                if !tables.insert(key) {
                    return Err(format!("第 {at} 行重复定义表 {trimmed}"));
                }
            } else if !trimmed.is_empty() && !trimmed.starts_with('#') && !line.contains('=') {
                return Err(format!("第 {at} 行不是完整的 TOML 语句（疑似被截断的值）"));
            }
        }
        let chars: Vec<char> = line.chars().collect();
        let mut j = 0;
        while j < chars.len() {
            let c = chars[j];
            if let Some(quote) = in_str {
                if c == '\\' && quote == '"' { j += 2; continue; }
                if c == quote { in_str = None; }
                j += 1;
                continue;
            }
            match c {
                '#' => break,
                '"' | '\'' => in_str = Some(c),
                '[' | '{' => depth += 1,
                ']' | '}' => depth -= 1,
                _ => {}
            }
            j += 1;
        }
    }
    if in_str.is_some() { return Err("字符串未闭合".to_string()); }
    if depth != 0 { return Err(format!("括号未闭合（深度 {depth}）")); }
    Ok(())
}

fn upsert(lines: &mut Vec<String>, name: &str) -> Result<bool, String> {
    let snapshot: Vec<&str> = lines.iter().map(String::as_str).collect();
    let mut changed = false;
    match section_bounds(&snapshot, name) {
        Some((start, end)) => {
            let mut handled = false;
            for i in (start + 1)..end {
                let trimmed = lines[i].trim();
                if !(trimmed.starts_with("features") && trimmed.contains('=')) { continue; }
                let value_end = value_span_end(lines, i);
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
        let Some((start, end)) = section_bounds(&snapshot, name) else { return false; };
        let mut i = start + 1;
        while i < end.min(lines.len()) {
            let trimmed = lines[i].trim();
            if trimmed.starts_with("features") && trimmed.contains(MARKER) {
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
                let value_end = value_span_end(lines, i);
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
        if let Some((start, end)) = section_bounds(&snapshot, name) {
            if lines[start].contains(MARKER)
                && lines[start + 1..end].iter().all(|line| line.trim().is_empty()) {
                let mut from = start;
                if from > 0 && lines[from - 1].trim().is_empty() { from -= 1; }
                lines.drain(from..end);
            }
        }
    }
    changed
}

/// 按开关更新 settings.toml 文本；返回 (新文本, 是否变化)。写前校验，绝不产出非法 TOML。
pub fn apply_hide_lsp(toml: &str, hide: bool) -> Result<(String, bool), String> {
    let mut lines: Vec<String> = toml.lines().map(str::to_string).collect();
    let mut changed = false;
    for server in PHP_SERVERS {
        changed |= if hide { upsert(&mut lines, server)? } else { remove(&mut lines, server) };
    }
    let mut out = lines.join("\n");
    if !out.is_empty() && !out.ends_with('\n') { out.push('\n'); }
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
}