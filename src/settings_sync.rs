//! 管理项目 `.openidea/settings.toml` 中 PHP 语言服务器的 `features` 覆盖：
//! 开关打开时从列表中去掉 `hover`（隐藏系统悬浮），关闭时只撤回本插件写入的行。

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

fn features_line() -> String {
    let items = FEATURES_WITHOUT_HOVER.iter().map(|f| format!("\"{f}\"")).collect::<Vec<_>>().join(", ");
    format!("features = [{items}] {MARKER}")
}

fn is_header(line: &str) -> bool {
    line.trim_start().starts_with('[')
}

fn section_header(name: &str) -> String {
    format!("[languageServers.{name}]")
}

fn section_bounds(lines: &[&str], name: &str) -> Option<(usize, usize)> {
    let header = section_header(name);
    let mut start = None;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if start.is_none() {
            let bare = trimmed.split('#').next().unwrap_or("").trim();
            if bare == header { start = Some(i); }
        } else if is_header(trimmed) {
            return Some((start.unwrap(), i));
        }
    }
    start.map(|s| (s, lines.len()))
}

fn upsert(lines: &mut Vec<String>, name: &str) -> Result<bool, String> {
    let snapshot: Vec<&str> = lines.iter().map(String::as_str).collect();
    let mut changed = false;
    match section_bounds(&snapshot, name) {
        Some((start, end)) => {
            let mut inserted = false;
            for i in (start + 1)..end {
                let trimmed = lines[i].trim();
                if trimmed.starts_with("features") && trimmed.contains('=') {
                    if trimmed.contains(MARKER) {
                        if lines[i] != features_line() {
                            lines[i] = features_line();
                            changed = true;
                        }
                    } else {
                        let original = lines[i].clone();
                        lines[i] = format!("{BACKUP_PREFIX}{original}");
                        lines.insert(i + 1, features_line());
                        changed = true;
                    }
                    inserted = true;
                    break;
                }
            }
            if !inserted {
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
            lines.push(format!("{} {MARKER}", section_header(name)));
            lines.push(features_line());
            changed = true;
        }
    }
    Ok(changed)
}

fn remove(lines: &mut Vec<String>, name: &str) -> bool {
    let snapshot: Vec<&str> = lines.iter().map(String::as_str).collect();
    let Some((start, mut end)) = section_bounds(&snapshot, name) else { return false; };
    let mut changed = false;
    let mut i = start + 1;
    while i < end && i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.starts_with("features") && trimmed.contains(MARKER) {
            let mut replacement: Option<String> = None;
            if i > start + 1 {
                let prev = lines[i - 1].trim();
                if let Some(backup) = prev.strip_prefix(BACKUP_PREFIX) {
                    replacement = Some(backup.to_string());
                    lines.remove(i - 1);
                    i -= 1;
                    end -= 1;
                }
            }
            match replacement {
                Some(original) => { lines[i] = original; }
                None => { lines.remove(i); end -= 1; }
            }
            changed = true;
            continue;
        }
        i += 1;
    }
    // 本插件整节追加的空壳（节头带标记且节内只剩空行）一并撤掉，还原用户原文件。
    if changed && lines[start].contains(MARKER)
        && lines[start + 1..end].iter().all(|line| line.trim().is_empty()) {
        let mut from = start;
        if from > 0 && lines[from - 1].trim().is_empty() { from -= 1; }
        lines.drain(from..end);
    }
    changed
}

/// 按开关更新 settings.toml 文本；返回 (新文本, 是否变化)。
pub fn apply_hide_lsp(toml: &str, hide: bool) -> Result<(String, bool), String> {
    let mut lines: Vec<String> = toml.lines().map(str::to_string).collect();
    let mut changed = false;
    for server in PHP_SERVERS {
        changed |= if hide { upsert(&mut lines, server)? } else { remove(&mut lines, server) };
    }
    let mut out = lines.join("\n");
    if !out.is_empty() && !out.ends_with('\n') { out.push('\n'); }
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
        assert!(enabled.contains(&format!("{BACKUP_PREFIX}features = [\"completion\", \"hover\"]")));
        assert!(enabled.contains(&features_line()));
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
}
