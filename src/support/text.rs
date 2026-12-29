#![allow(clippy::indexing_slicing)] // 手写字节游标/行索引：越界由扫描器与有界循环排除（豁免政策见 lib.rs）
//! 位置与编辑工具：字节偏移 ↔ 编辑器 Range/Position 的共用转换。

use openidea_plugin::{Position, Range, TextEdit, text};

/// 字节偏移区间 → 编辑器 Range（一次性区间用；循环内多区间请用 [`LineIndex`]）。
pub fn byte_range(text: &str, start: usize, end: usize) -> Range {
    Range { start: text::position(text, start), end: text::position(text, end) }
}

/// 行首偏移表：把「字节偏移 → Position」从 O(n) 降为 O(log n)。
/// `text::position` 每次全扫前文，多锚点换算（诊断/镜片/导航边）会 O(n²)，
/// 大文件直接打爆编辑窗（0.5.19 复查）。
pub struct LineIndex {
    line_starts: Vec<usize>,
}

impl LineIndex {
    pub fn new(text: &str) -> Self {
        let mut line_starts = vec![0usize];
        line_starts.extend(text.bytes().enumerate().filter_map(|(i, b)| (b == b'\n').then_some(i + 1)));
        Self { line_starts }
    }

    /// 与 `text::position` 等价，O(log n)。
    pub fn position(&self, text: &str, at: usize) -> Position {
        let at = at.min(text.len());
        let line = match self.line_starts.binary_search(&at) {
            Ok(i) => i,
            Err(i) => i - 1,
        };
        let line_start = self.line_starts[line];
        let character = text[line_start..at].chars().map(|c| c.len_utf16() as u32).sum();
        Position { line: line as u32, character }
    }

    /// 字节偏移区间 → 编辑器 Range。
    pub fn range(&self, text: &str, start: usize, end: usize) -> Range {
        Range { start: self.position(text, start), end: self.position(text, end) }
    }
}

/// 从 `at` 向前回溯标识符字符（词首），索引越界安全（`get`，非字节切片）。
pub fn word_start_before(bytes: &[u8], mut at: usize) -> usize {
    while at > 0 {
        match bytes.get(at - 1) {
            Some(&c) if c.is_ascii_alphanumeric() || c == b'_' => at -= 1,
            _ => break,
        }
    }
    at
}

/// 在 `at` 处插入空编辑（用于插入 `use` 等）。
pub fn insert_edit(text: &str, at: usize, body: &str) -> TextEdit {
    let pos = text::position(text, at.min(text.len()));
    TextEdit { range: Range { start: pos, end: pos }, text: body.to_string() }
}

/// 选区 `outer` 与 `inner` 是否有交集（纯光标也算落在里面）。
pub fn touches(outer: Range, inner: Range) -> bool {
    let before = |a: Position, b: Position| a.line < b.line || (a.line == b.line && a.character <= b.character);
    before(inner.start, outer.end) && before(outer.start, inner.end)
}

/// `start` 前一字节是否为 `$`（判定变量）。
pub fn byte_before_dollar(text: &str, start: usize) -> bool {
    start.checked_sub(1).and_then(|i| text.as_bytes().get(i)).copied() == Some(b'$')
}

/// 路径 → 可点击的 `file://` URI。
/// IDE 的 sourceLink 解析该链接打开文件（Windows 盘符路径在 OpenIDEA 0.1.63+ 已正确解析）。
pub fn file_uri(path: &str) -> String {
    let p = path.replace('\\', "/").replace('%', "%25").replace(' ', "%20");
    if p.starts_with('/') { format!("file://{p}") } else { format!("file:///{p}") }
}

/// 路径 + 0-based 行号 → 可点击并定位到行的 `file://` 链接（`#L行`，1-based）。
/// sourceLink 支持 `#L12,5` 形态（行 1-based、列 1-based），只给行时定位到该行行首。
pub fn file_uri_at(path: &str, line: Option<u32>) -> String {
    match line {
        Some(l) => format!("{}#L{}", file_uri(path), l + 1),
        None => file_uri(path),
    }
}

/// 项目内相对路径 → 绝对路径：已是绝对路径（`/` 开头或盘符）原样返回，否则拼项目根。
/// 来源链接必须是绝对路径——相对路径拼出的 `file:///code/…` 是无效 URL，点击无法跳转。
pub fn absolutize(root: Option<&str>, path: &str) -> String {
    let bytes = path.as_bytes();
    let is_abs = path.starts_with('/') || path.starts_with('\\') || bytes.get(1) == Some(&b':');
    if is_abs {
        return path.to_string();
    }
    match root {
        Some(r) if !r.is_empty() => format!(
            "{}/{}",
            r.trim_end_matches(['/', '\\']),
            path.trim_start_matches(['/', '\\'])
        ),
        _ => path.to_string(),
    }
}


/// 遍历代码区（跳过字符串、注释、heredoc）的每个调用 `(` 位置，回调返回 false 则停止。
///
/// 用于弃用诊断、行内提示等按调用点扫描的场景——避免在字符串/注释里误报。
/// 回调收到的是 `(` 的字节偏移。
pub fn for_each_call_paren(text: &str, mut f: impl FnMut(usize) -> bool) {
    let b = text.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            // 行注释
            b'#' | b'/' if (b[i] == b'#') || (i + 1 < b.len() && b[i + 1] == b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            // 块注释
            b'/' if i + 1 < b.len() && b[i + 1] == b'*' => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(b.len());
            }
            // 字符串
            b'\'' | b'"' => {
                let q = b[i];
                i += 1;
                while i < b.len() {
                    if b[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b[i] == q {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            // heredoc / nowdoc
            b'<' if text[i..].starts_with("<<<") => {
                i = skip_heredoc(text, i);
            }
            b'(' => {
                if !f(i) {
                    return;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
}

/// 跳过 heredoc/nowdoc（与 parse 层一致的简化版）。
fn skip_heredoc(text: &str, i: usize) -> usize {
    let b = text.as_bytes();
    let after = &text[i + 3..];
    let trimmed = after.trim_start();
    let label_start = i + 3 + (after.len() - trimmed.len());
    let mut j = label_start;
    if j < b.len() && (b[j] == b'\'' || b[j] == b'"') {
        j += 1;
        while j < b.len() && b[j] != b'\'' && b[j] != b'"' {
            j += 1;
        }
    }
    let label = text[label_start..j].trim_matches(['\'', '"']).to_string();
    let mut k = j;
    while k < b.len() {
        if b[k] == b'\n' {
            let mut m = k + 1;
            while m < b.len() && (b[m] == b' ' || b[m] == b'\t') {
                m += 1;
            }
            if text[m..].starts_with(&label) {
                let after_label = m + label.len();
                if after_label >= b.len() || b[after_label] == b';' || b[after_label] == b'\n' || b[after_label] == b'\r' {
                    return (after_label + 1).min(b.len());
                }
            }
            k += 1;
            continue;
        }
        k += 1;
    }
    b.len()
}


#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing)] // 测试按构造好的合法偏移切片
    use super::*;

    #[test]
    fn line_index_matches_sdk_position() {
        // 空行 / CRLF / BMP 汉字 / 代理对 / 尾行无换行——全偏移与 SDK 逐一等价。
        let text = "<?php\r\n\n// 中文注释\u{1F600}\nuse App\\\u{20001};\nx";
        let ix = LineIndex::new(text);
        for at in 0..=text.len() {
            if !text.is_char_boundary(at) {
                continue;
            }
            let want = text::position(text, at);
            let got = ix.position(text, at);
            assert_eq!((got.line, got.character), (want.line, want.character), "at={at}");
        }
    }

    #[test]
    fn line_index_range_equals_byte_range() {
        let text = "a\nbb\nccc";
        let ix = LineIndex::new(text);
        for (s, e) in [(0, 1), (2, 4), (5, 8), (1, 8), (0, 0)] {
            assert_eq!(ix.range(text, s, e), byte_range(text, s, e), "({s},{e})");
        }
        // 越界偏移按文本长截断（与 position 一致）。
        assert_eq!(ix.position(text, 999), text::position(text, 999));
    }

    #[test]
    fn absolutize_joins_root_and_keeps_absolute_paths() {
        // 来源链接契约（0.6.4）：相对路径拼项目根，绝对路径原样返回。
        assert_eq!(absolutize(Some("D:/proj"), "src/a.php"), "D:/proj/src/a.php");
        assert_eq!(absolutize(Some("/project/"), "/abs/a.php"), "/abs/a.php");
        assert_eq!(absolutize(Some("C:/p"), "D:/other/a.php"), "D:/other/a.php");
        assert_eq!(absolutize(None, "src/a.php"), "src/a.php");
    }

    #[test]
    fn file_uri_at_appends_one_based_line_anchor() {
        assert_eq!(file_uri_at("D:/proj/a.php", Some(0)), "file:///D:/proj/a.php#L1");
        assert_eq!(file_uri_at("D:/proj/a.php", Some(4)), "file:///D:/proj/a.php#L5");
        assert_eq!(file_uri_at("D:/proj/a.php", None), "file:///D:/proj/a.php");
    }
}
