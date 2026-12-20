//! 项目内调用样例：悬浮卡片附带本项目对目标函数/方法的真实调用。
//!
//! 经 IDE 的项目全文搜索（`search_text`）取少量调用行；定义行（`function foo(`
//! 之类）不算用法。结果由调用方按名字缓存（TTL），悬浮热路径不重复搜索。

use openidea_plugin::host;
use openidea_plugin::{TextQuery, TextSearch};

use crate::content::source::locate_project;
use crate::support::text::file_uri;

/// 最多展示的调用样例数。
pub const MAX_SAMPLES: usize = 3;
/// 每个 TTL 窗口内允许的新搜索次数（缓存命中不计），防大项目连环悬停打爆全文搜索。
pub const SEARCH_BUDGET: u32 = 8;
/// 搜索最多取多少行（先过滤定义行，再截断展示）。
const SEARCH_LIMIT: u32 = 16;

/// 一处调用样例：相对路径、绝对路径、1 起行号、行文本（已截断与转义）。
pub struct Usage {
    pub relative: String,
    pub absolute: String,
    pub line_no: u32,
    pub line: String,
}

/// 项目中对 `name` 的调用样例（最多 [`MAX_SAMPLES`] 条）。
pub fn find_usages(doc_path: &str, name: &str) -> Vec<Usage> {
    if name.is_empty() || name.len() > 128 {
        return Vec::new();
    }
    let Some(projects) = host::projects().ok() else { return Vec::new() };
    let Some(project) = locate_project(&projects, doc_path) else { return Vec::new() };
    let root = project.root().unwrap_or_default();
    let query = TextQuery {
        pattern: format!(r"\b{}\s*\(", regex_escape(name)),
        regex: true,
        case_sensitive: false,
        whole_word: false,
        exclude: vec!["**/vendor/**".into(), "**/node_modules/**".into(), "**/.git/**".into()],
        ..TextQuery::default()
    };
    let Ok(TextSearch { matches, .. }) = project.search_text(&query, SEARCH_LIMIT) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for m in matches {
        let line = m.line.trim();
        if is_definition_line(line, name) {
            continue;
        }
        let relative = m
            .location
            .path
            .strip_prefix(&root)
            .unwrap_or(&m.location.path)
            .trim_start_matches(['/', '\\'])
            .to_string();
        // 文件隔离：只收 PHP 家族（.php/.phtml/.inc/.phpN）——语言混写模板
        // （blade.php、.phtml、Twig 里嵌 PHP）都落在这些后缀里，js/css/md 命中丢弃。
        if !is_php_path(&m.location.path) {
            continue;
        }
        out.push(Usage {
            relative,
            absolute: m.location.path.clone(),
            line_no: m.location.range.start.line + 1,
            line: truncate(line, 120).replace('`', "'"),
        });
        if out.len() >= MAX_SAMPLES {
            break;
        }
    }
    out
}

/// 卡片「项目内用法」段：`name` 在项目中的调用行（无样例时 `None`）。
pub fn usages_block(doc_path: &str, name: &str) -> Option<String> {
    let usages = find_usages(doc_path, name);
    format_usages_block(&usages)
}

/// 把用法样例行拼成卡片段（图优先路径与全文搜索路径共用同一格式）。
pub fn format_usages_block(usages: &[Usage]) -> Option<String> {
    if usages.is_empty() {
        return None;
    }
    let rows: Vec<String> = usages
        .iter()
        .map(|u| {
            format!(
                "- [`{}:{}`]({}#L{}) `{}`",
                u.relative,
                u.line_no,
                file_uri(&u.absolute),
                u.line_no,
                u.line
            )
        })
        .collect();
    Some(format!("### 项目内用法\n\n{}", rows.join("\n")))
}

/// 是否 PHP 家族路径（语言混写模板兼容：后缀家族覆盖 blade.php / .phtml / .inc）。
fn is_php_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".php") || lower.ends_with(".phtml") || lower.ends_with(".inc") {
        return true;
    }
    // 历史多版本后缀：.php3 … .php8
    lower
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.strip_prefix("php").is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())))
}

/// 该行是否是 `name` 的定义（`function foo(` / `def foo(` 之类），而非调用。
/// 比较一律走字符边界（`str::get`）：按字节切片会切穿多字节字符直接 panic（审核 P2）。
fn is_definition_line(line: &str, name: &str) -> bool {
    for marker in ["function ", "function&", "def ", "fn ", "func "] {
        let Some(at) = line.find(marker) else { continue };
        let rest = line[at + marker.len()..].trim_start_matches(['&', ' ']);
        let Some(head) = rest.get(..name.len()) else { continue };
        if head.eq_ignore_ascii_case(name) {
            let after = rest.get(name.len()..).unwrap_or_default();
            if !after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
                return true;
            }
        }
    }
    false
}

/// 正则元字符转义（调用名可能含 `\` 等）。
fn regex_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if matches!(c, '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '^' | '$') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// 按字符截断（UTF-8 安全）。
fn truncate(line: &str, max: usize) -> String {
    if line.chars().count() <= max {
        return line.to_string();
    }
    let cut: String = line.chars().take(max.saturating_sub(1)).collect();
    format!("{cut}…")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing)] // fuzz 片段表的固定下标（种子确定）
    use super::*;
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::{Location, Position, Range, TextMatch, TextSearch};

    #[test]
    fn php_path_isolation_allows_mixed_templates() {
        // 文件隔离：js/css/md 命中丢弃；语言混写模板（blade.php / .phtml / .inc / .php8）保留。
        assert!(is_php_path("D:/app/Service.php"));
        assert!(is_php_path("/x/y.blade.php"));
        assert!(is_php_path("/views/index.phtml"));
        assert!(is_php_path("/legacy/util.inc"));
        assert!(is_php_path("/old/a.php8"));
        assert!(!is_php_path("/static/app.js"));
        assert!(!is_php_path("/readme.md"));
        assert!(!is_php_path("/style.css"));
        assert!(!is_php_path("/tpl.html.twig"));
    }

    #[test]
    fn filters_definition_lines_and_escapes_regex() {
        assert!(is_definition_line("function legacySend() {}", "legacySend"));
        assert!(is_definition_line("    public static function isBanned(string $id): bool {}", "isBanned"));
        assert!(is_definition_line("export function foo() {", "foo"));
        assert!(!is_definition_line("$banned = $this->limit->isBanned($id);", "isBanned"));
        assert!(!is_definition_line("factory($x);", "factory"));
        assert_eq!(regex_escape("a\\b.c"), "a\\\\b\\.c");
        assert_eq!(truncate("abcdef", 4), "abc…");
    }

    #[test]
    fn definition_filter_is_utf8_safe() {
        // 审核 P2 夹具：中文函数名的定义行里带 trim( 调用——不得 panic，
        // 且不算 trim 的定义（它是含 trim 调用的用法行）。
        let line = "function 中文名() { return trim($x); }";
        assert!(!is_definition_line(line, "trim"), "带调用的定义行不算该调用的定义");
        assert!(is_definition_line(line, "中文名"), "多字节名字的定义行要能识别");
        // 名字长度落在多字节字符中间：旧实现按字节切片直接 panic
        assert!(!is_definition_line("function 中文名($x) {}", "tr"));
    }

    #[test]
    fn usage_block_lists_call_sites_not_definitions() {
        let _mock = MockHost::install();
        _mock.on_search(|_q, _l| {
            Ok(TextSearch {
                matches: vec![
                    TextMatch {
                        location: Location {
                            path: "/project/app/Http/LimitController.php".into(),
                            range: Range::new(Position::new(41, 4), Position::new(41, 20)),
                        },
                        line: "        $banned = $this->limit->isBanned($id);".into(),
                    },
                    TextMatch {
                        location: Location {
                            path: "/project/app/service/LimitService.php".into(),
                            range: Range::new(Position::new(9, 0), Position::new(9, 40)),
                        },
                        line: "    public static function isBanned(string $id): bool {}".into(),
                    },
                ],
                limit_hit: false,
            })
        });
        let block = usages_block("/project/app/Http/LimitController.php", "isBanned").expect("应有用法样例");
        assert!(block.starts_with("### 项目内用法"), "{block}");
        assert!(block.contains("`app/Http/LimitController.php:42`"), "{block}");
        assert!(block.contains("$this->limit->isBanned($id)"), "{block}");
        assert!(block.contains("#L42"), "{block}");
        assert!(!block.contains("LimitService.php"), "定义行不算用法：{block}");
    }

    #[test]
    fn usage_block_survives_multibyte_definition_lines() {
        // 悬停 trim 时命中「function 中文名() { return trim($x); }」——旧行为按
        // 字节切片 panic 中止整个 hover 请求（审核 P2 的悬停复现）。
        let _mock = MockHost::install();
        _mock.on_search(|_q, _l| {
            Ok(TextSearch {
                matches: vec![TextMatch {
                    location: Location {
                        path: "/project/app/helpers.php".into(),
                        range: Range::new(Position::new(3, 0), Position::new(3, 30)),
                    },
                    line: "function 中文名() { return trim($x); }".into(),
                }],
                limit_hit: false,
            })
        });
        let block = usages_block("/project/app/helpers.php", "trim").expect("该行是 trim 的调用样例");
        assert!(block.contains("trim($x)"), "{block}");
        assert!(block.contains("helpers.php:4"), "{block}");
    }

    /// 确定性多字节 fuzz：定义过滤/截断/正则转义对任意混合输入不 panic（UTF-8 切片兜底）。
    #[test]
    fn multibyte_fuzz_never_panics_in_usage_filter() {
        let pieces: [&str; 12] = ["态", "中", "文名", "trim", "function ", "def ", "$", "_x", "(", ")", "\n", "\\"];
        let mut seed = 0x1319_8A2E_0370_7344u64;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed
        };
        for _ in 0..500u32 {
            let n = (next() % 16) as usize + 1;
            let mut text = String::new();
            for _ in 0..n {
                text.push_str(pieces[(next() % pieces.len() as u64) as usize]);
            }
            let _ = is_definition_line(&text, "trim");
            let _ = is_definition_line(&text, "中文名");
            let _ = truncate(&text, 120);
            let _ = regex_escape(&text);
        }
    }
}
