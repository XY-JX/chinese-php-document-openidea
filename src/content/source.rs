//! 项目源码卡片：开关开启时为框架/自定义符号生成悬浮。
//!
//! 远程符号命中链（`find_hits`/`find_definition`/`source_hover`）已随预热
//! 队列删除——事实由 `DocumentIndexer::index` 回填，请求路径零远程。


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

