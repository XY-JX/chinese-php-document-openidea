//! 位置与编辑工具：字节偏移 ↔ 编辑器 Range/Position 的共用转换。

use openidea_plugin::{Position, Range, TextEdit, text};

/// 字节偏移区间 → 编辑器 Range。
pub fn byte_range(text: &str, start: usize, end: usize) -> Range {
    Range { start: text::position(text, start), end: text::position(text, end) }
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
pub fn file_uri(path: &str) -> String {
    let p = path.replace('\\', "/").replace('%', "%25").replace(' ', "%20");
    if p.starts_with('/') { format!("file://{p}") } else { format!("file:///{p}") }
}
