//! 项目源码卡片：开关开启时为框架/自定义符号生成悬浮。
//!
//! 查项目符号索引取定义行与注释；`preferred` 为接收者解析出的类短名，
//! 命中时只展示对应实现，其余作兜底。
//!
//! 内部以 `find_hits` 统一做「定位项目 → 过滤候选 → 读文件 → 抽定义」的
//! IPC 链，`find_definition` 与 `source_hover` 都复用它，避免重复查询。

use openidea_plugin::host;

use crate::content::card::render_source_block;
use crate::parse::receiver;
use crate::parse::source_docs;

/// 在项目列表中定位当前文档所属项目（按路径前缀，找不到取第一个）。
pub fn locate_project<'a>(
    projects: &'a [openidea_plugin::host::Project],
    doc_path: &str,
) -> Option<&'a openidea_plugin::host::Project> {
    projects
        .iter()
        .find(|p| p.root().ok().is_some_and(|root| doc_path.starts_with(&root)))
        .or_else(|| projects.first())
}

/// 一次符号命中：容器名、结构化定义、相对/绝对路径。
pub struct SymbolHit {
    pub container: Option<String>,
    pub definition: source_docs::Definition,
    pub relative: String,
    pub absolute: String,
}

/// 查项目符号索引，返回匹配符号的定义命中（最多 3 个，接收者消歧后优先）。
pub fn find_hits(doc_path: &str, name: &str, preferred: Option<&str>, language: &str) -> Vec<SymbolHit> {
    let Some(projects) = host::projects().ok() else { return Vec::new() };
    let Some(project) = locate_project(&projects, doc_path) else { return Vec::new() };
    let root = project.root().unwrap_or_default();
    let Some(symbols) = project.symbols(name, 8).ok() else { return Vec::new() };
    let candidates: Vec<_> = symbols.iter().filter(|s| s.name.eq_ignore_ascii_case(name)).collect();
    // 接收者消歧：preferred 命中只留对应实现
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
    let mut hits = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for symbol in picked.iter().take(3) {
        let relative = symbol.location.path.strip_prefix(&root)
            .unwrap_or(&symbol.location.path).trim_start_matches(['/', '\\']);
        let marker = format!("{relative}:{}", symbol.location.range.start.line);
        if seen.contains(&marker) { continue; }
        seen.push(marker);
        let Ok(source) = project.read_file(relative) else { continue; };
        let Some(definition) = source_docs::extract_definition_for(&source, name, language) else { continue; };
        hits.push(SymbolHit {
            container: symbol.container.clone(),
            definition,
            relative: relative.to_string(),
            absolute: symbol.location.path.clone(),
        });
    }
    hits
}

/// 查首个匹配符号的结构化定义（供签名帮助/行内提示复用）。
pub fn find_definition(doc_path: &str, name: &str, preferred: Option<&str>, language: &str) -> Option<source_docs::Definition> {
    find_hits(doc_path, name, preferred, language)
        .into_iter()
        .next()
        .map(|h| h.definition)
}

/// 开关开启时为框架/自定义符号生成悬浮卡片。
pub fn source_hover(doc_path: &str, name: &str, preferred: Option<&str>, language: &str) -> Option<String> {
    let hits = find_hits(doc_path, name, preferred, language);
    if hits.is_empty() {
        return None;
    }
    let blocks: Vec<String> = hits
        .iter()
        .map(|h| render_source_block(&h.container, &h.definition, &h.relative, &h.absolute, language))
        .collect();
    Some(blocks.join("\n\n---\n\n"))
}
