//! 项目源码卡片：开关开启时为框架/自定义符号生成悬浮。
//!
//! 查项目符号索引取定义行与注释；`preferred` 为接收者解析出的类短名，
//! 命中时只展示对应实现，其余作兜底。

use openidea_plugin::host;

use crate::content::card::render_source_block;
use crate::parse::receiver;
use crate::parse::source_docs;

/// 查项目符号索引，返回首个匹配符号的结构化定义（供签名帮助/行内提示复用）。
pub fn find_definition(doc_path: &str, name: &str, preferred: Option<&str>, language: &str) -> Option<source_docs::Definition> {
    let projects = host::projects().ok()?;
    let project = projects.iter()
        .find(|p| p.root().ok().is_some_and(|root| doc_path.starts_with(&root)))
        .or_else(|| projects.first())?;
    let root = project.root().unwrap_or_default();
    let symbols = project.symbols(name, 8).ok()?;
    let candidates: Vec<_> = symbols.iter().filter(|s| s.name.eq_ignore_ascii_case(name)).collect();
    let picked: Vec<_> = match preferred {
        Some(preferred) => {
            let matched: Vec<_> = candidates.iter().copied()
                .filter(|s| s.container.as_deref()
                    .map(|c| receiver::short_name(c).eq_ignore_ascii_case(preferred))
                    .unwrap_or(false))
                .collect();
            if matched.is_empty() { candidates } else { matched }
        }
        None => candidates,
    };
    for symbol in picked.iter().take(3) {
        let relative = symbol.location.path.strip_prefix(&root)
            .unwrap_or(&symbol.location.path).trim_start_matches(['/', '\\']);
        let Ok(source) = project.read_file(relative) else { continue; };
        if let Some(definition) = source_docs::extract_definition_for(&source, name, language) {
            return Some(definition);
        }
    }
    None
}

/// 开关开启时为框架/自定义符号生成悬浮卡片。
pub fn source_hover(doc_path: &str, name: &str, preferred: Option<&str>, language: &str) -> Option<String> {
    let projects = host::projects().ok()?;
    let project = projects.iter()
        .find(|p| p.root().ok().is_some_and(|root| doc_path.starts_with(&root)))
        .or_else(|| projects.first())?;
    let root = project.root().unwrap_or_default();
    let symbols = project.symbols(name, 8).ok()?;
    let candidates: Vec<_> = symbols.iter().filter(|s| s.name.eq_ignore_ascii_case(name)).collect();
    let picked: Vec<_> = match preferred {
        Some(preferred) => {
            let matched: Vec<_> = candidates.iter().copied()
                .filter(|s| s.container.as_deref()
                    .map(|c| receiver::short_name(c).eq_ignore_ascii_case(preferred))
                    .unwrap_or(false))
                .collect();
            if matched.is_empty() { candidates } else { matched }
        }
        None => candidates,
    };
    let mut blocks: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for symbol in picked.iter().take(3) {
        let relative = symbol.location.path.strip_prefix(&root)
            .unwrap_or(&symbol.location.path).trim_start_matches(['/', '\\']);
        let marker = format!("{relative}:{}", symbol.location.range.start.line);
        if seen.contains(&marker) { continue; }
        seen.push(marker);
        let Ok(source) = project.read_file(relative) else { continue; };
        let Some(definition) = source_docs::extract_definition_for(&source, name, language) else { continue; };
        blocks.push(render_source_block(&symbol.container, &definition, relative, &symbol.location.path, language));
    }
    if blocks.is_empty() { return None; }
    Some(blocks.join("\n\n---\n\n"))
}
