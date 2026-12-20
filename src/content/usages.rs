//! 项目内调用样例：悬浮卡片附带本项目对目标函数/方法的真实调用。
//!
//! 用法样例只出自 `DocumentIndexer` 反向图（`format_usages_block` 统一渲染）。
//! 全文搜索取样（`find_usages`/`usages_block`）已随预热队列删除：大项目上
//! `search_text` 秒级且需求无界，正是「补全中」永不见底的病根。


/// 最多展示的调用样例数。
pub const MAX_SAMPLES: usize = 3;

use crate::support::text::file_uri;

/// 一处调用样例：相对路径、绝对路径、1 起行号、行文本（已截断与转义）。
pub struct Usage {
    pub relative: String,
    pub absolute: String,
    pub line_no: u32,
    pub line: String,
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

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing)] // 测试断言的固定下标
    use super::*;

    fn sample(rel: &str, line_no: u32, line: &str) -> Usage {
        Usage { relative: rel.into(), absolute: format!("/project/{rel}"), line_no, line: line.into() }
    }

    #[test]
    fn format_block_lists_call_sites() {
        let block = format_usages_block(&[sample("app/Http/LimitController.php", 42, "$banned = $this->limit->isBanned($id);")])
            .expect("应有用法样例");
        assert!(block.starts_with("### 项目内用法"), "{block}");
        assert!(block.contains("`app/Http/LimitController.php:42`"), "{block}");
        assert!(block.contains("$this->limit->isBanned($id)"), "{block}");
        assert!(block.contains("#L42"), "{block}");
    }

    #[test]
    fn format_block_handles_multibyte_lines() {
        // 多字节行文本不得 panic（审核 P2 的悬停复现）。
        let block = format_usages_block(&[sample("app/helpers.php", 4, "function 中文名() { return trim($x); }")])
            .expect("该行是调用样例");
        assert!(block.contains("trim($x)"), "{block}");
        assert!(block.contains("helpers.php:4"), "{block}");
    }

    #[test]
    fn format_block_empty_is_none() {
        assert!(format_usages_block(&[]).is_none());
    }

    /// 确定性多字节 fuzz：渲染对任意混合行文本不 panic。
    #[test]
    fn multibyte_fuzz_never_panics_in_format() {
        let pieces: [&str; 12] = ["态", "中", "文名", "trim", "function ", "def ", "$", "_x", "(", ")", "\n", "\\"];
        let mut seed = 0x1319_8A2E_0370_7344u64;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed
        };
        for _ in 0..200u32 {
            let n = (next() % 16) as usize + 1;
            let mut text = String::new();
            for _ in 0..n {
                text.push_str(pieces[(next() % pieces.len() as u64) as usize]);
            }
            let _ = format_usages_block(&[sample("a.php", 1, &text)]);
        }
    }
}
