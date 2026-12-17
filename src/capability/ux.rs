//! UX 面：装订线快捷动作（[`HoverActions`]）与命令面板搜索（[`SearchProvider`]）。
//! 「N 处用法」镜片在 [`crate::capability::signature`] 的 `LanguageFeatures` 实现里。

use openidea_plugin::language_features::{HoverAction, HoverActions};
use openidea_plugin::search::{SearchItem, SearchPage, SearchProvider, SearchTarget};
use openidea_plugin::{Error, Invocation, providers::Document};

use crate::app::ChinesePhpDocument;
use crate::content::docs;

/// 搜索分类 id（`[[contributes.searchCategories]]`）。
pub const SEARCH_CATEGORY: &str = "php-docs";

impl HoverActions for ChinesePhpDocument {
    /// 装订线动作：文件首行起整文件范围一个「刷新缓存」按钮（复用 `reindex`）。
    fn hover_actions(&mut self, doc: &Document) -> Vec<HoverAction> {
        if doc.language != "php" {
            return Vec::new();
        }
        let last_line = doc.text.lines().count().saturating_sub(1) as u32;
        vec![HoverAction {
            line: 0,
            start_line: 0,
            end_line: last_line,
            icon: Some("refresh".into()),
            label: "刷新缓存".into(),
            tooltip: Some("PHP 中文助手：清理解析/用法缓存，按需重建".into()),
            command: "reindex".into(),
            argument: None,
        }]
    }
}

impl SearchProvider for ChinesePhpDocument {
    /// 命令面板搜索「PHP 中文文档」：内置函数中文文档 + 项目符号用法。
    /// 纯本地查表（文档表 + 反向图），绝不发起远程查询。
    fn search(&mut self, category: &str, query: &str, limit: u32, _ctx: &Invocation) -> Result<SearchPage, Error> {
        if category != SEARCH_CATEGORY {
            return Ok(SearchPage::default());
        }
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return Ok(SearchPage::default());
        }
        let limit = limit.min(50) as usize;
        let mut items: Vec<SearchItem> = Vec::new();

        // 1) 内置函数/常量：前缀命中优先，再收子串命中。
        for name in docs::BUILTIN_NAMES.iter() {
            if items.len() >= limit {
                break;
            }
            let lower = name.to_ascii_lowercase();
            if !lower.starts_with(&needle) && !lower.contains(&needle) {
                continue;
            }
            let summary = docs::document_for(name).or_else(|| docs::original_for(name)).and_then(first_line);
            items.push(SearchItem {
                id: format!("doc-{name}"),
                title: format!("{name}()"),
                description: summary,
                target: SearchTarget::Command { id: "show-doc".into(), arg: Some((*name).to_string()) },
            });
        }

        // 2) 项目符号（图索引里的定义）：命中有用法数说明。
        if items.len() < limit {
            let nav = self.nav.borrow();
            let mut defs: Vec<(String, u32, String)> = Vec::new();
            for (key, sample) in nav.defs_all() {
                let name = match key.rsplit_once('#') {
                    Some((_, n)) => n.to_string(),
                    None => key.rsplit('\\').next().unwrap_or(&key).to_string(),
                };
                if !name.to_ascii_lowercase().contains(&needle) {
                    continue;
                }
                defs.push((name, sample.line_no, sample.path));
            }
            defs.sort();
            defs.dedup();
            for (name, line_no, path) in defs.into_iter().take(limit.saturating_sub(items.len())) {
                let count = nav.count_for_name(&name);
                items.push(SearchItem {
                    id: format!("use-{path}:{line_no}"),
                    title: name.clone(),
                    description: Some(format!("{count} 处用法")),
                    target: SearchTarget::Command { id: "show-usages".into(), arg: Some(name) },
                });
            }
        }

        Ok(SearchPage { items, has_more: false })
    }
}

/// 文档首段一句话（搜索结果描述用）。
fn first_line(doc: &str) -> Option<String> {
    doc.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let line: String = line.chars().take(80).collect();
            line.replace('`', "'")
        })
}


#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing)] // 测试断言的固定下标（动作取 [0]，种子确定）
    use super::*;
    use crate::app::UsageSample;
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::search::SearchTarget;

    #[test]
    fn search_matches_builtins_first() {
        let mock = MockHost::install();
        let ctx = mock.invocation();
        let mut app = ChinesePhpDocument::default();
        let page = app.search(SEARCH_CATEGORY, "strl", 10, &ctx).unwrap();
        assert!(page.items.iter().any(|i| i.title == "strlen()"), "{:?}", page.items);
        let item = page.items.iter().find(|i| i.title == "strlen()").unwrap();
        assert!(matches!(&item.target, SearchTarget::Command { id, arg: Some(a) } if id == "show-doc" && a == "strlen"));
    }

    #[test]
    fn search_unknown_category_and_empty_query() {
        let mock = MockHost::install();
        let ctx = mock.invocation();
        let mut app = ChinesePhpDocument::default();
        assert!(app.search("other", "strl", 10, &ctx).unwrap().items.is_empty());
        assert!(app.search(SEARCH_CATEGORY, "  ", 10, &ctx).unwrap().items.is_empty());
    }

    #[test]
    fn search_lists_project_defs_with_usage_counts() {
        let mock = MockHost::install();
        let ctx = mock.invocation();
        let mut app = ChinesePhpDocument::default();
        app.record_nav(
            "/project/a.php",
            vec![("helper".to_string(), UsageSample { path: "/project/a.php".into(), line_no: 2, line: "function helper() {}".into() })],
            vec![("helper".to_string(), UsageSample { path: "/project/b.php".into(), line_no: 7, line: "helper(1);".into() })],
        );
        let page = app.search(SEARCH_CATEGORY, "hel", 10, &ctx).unwrap();
        let item = page.items.iter().find(|i| i.title == "helper").expect("应命中项目符号");
        assert_eq!(item.description.as_deref(), Some("1 处用法"));
        assert!(matches!(&item.target, SearchTarget::Command { id, .. } if id == "show-usages"));
    }

    #[test]
    fn hover_actions_cover_whole_php_file() {
        let mock = MockHost::install();
        let mut app = ChinesePhpDocument::default();
        let doc = Document { language: "php".into(), text: "<?php\na();\nb();\n".into(), ..Document::default() };
        let actions = app.hover_actions(&doc);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].command, "reindex");
        assert_eq!(actions[0].end_line, 2);
        let other = Document { language: "python".into(), text: "x".into(), ..Document::default() };
        assert!(app.hover_actions(&other).is_empty());
        drop(mock);
    }
}
