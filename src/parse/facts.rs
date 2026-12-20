//! 索引期事实表：`DocumentIndexer::index` 逐文件回填，请求路径纯本地读。
//!
//! 这是「一次解决」的核心：把原先分散在 `project.symbols` / `read_file` /
//! `search_text` 上的远程查找（30~500ms/次，且在事件回调里消化）全部搬到
//! 索引回调里——宿主本来就为每个文档回调我们一次，源码文本与符号表都在手上。
//! 预热队列随之消失，「补全中」这个状态也不复存在：索引没好就显示「索引中」，
//! 索引好了数据就在表里。

use std::collections::HashMap;

use crate::parse::source_docs::Definition;

/// 项目里的一个类：FQN、定义位置、docblock 摘要、是否注解类。
#[derive(Clone)]
pub struct ClassInfo {
    pub fqn: String,
    pub path: String,
    pub range: openidea_plugin::Range,
    pub doc: String,
    pub is_annotation: bool,
}

/// 一条定义事实：索引期从宿主符号 + 源码窗口抽出的结构化定义。
#[derive(Clone)]
pub struct DefFact {
    /// 定义所在文件（重索引换血用）。
    pub owner: String,
    /// 所属类（宿主符号的 container 原样；裸函数为 `None`）。
    pub container: Option<String>,
    /// 定义文件绝对路径。
    pub path: String,
    /// 项目相对路径（卡片渲染用）。
    pub relative: String,
    /// 符号名范围（跳转落位）。
    pub range: openidea_plugin::Range,
    /// 结构化定义：签名 + docblock + 弃用标记。
    pub definition: Definition,
}

/// 同名事实过多时每名保留的候选数（接收者消歧后取首）。
const PER_NAME: usize = 8;
/// 全局 defs 上限（超出停止收录，索引期 O(1) 判定）。
const MAX_DEFS: usize = 16_384;
/// 全局 classes 上限。
const MAX_CLASSES: usize = 16_384;

/// 索引期事实表。所有请求路径（悬停/诊断/补全/跳转）只读这里，零远程。
#[derive(Default)]
pub struct FactStore {
    /// 名（小写）→ 定义事实（同名多容器并存，容器消歧在查找时做）。
    defs: HashMap<String, Vec<DefFact>>,
    /// 类短名（小写）→ 同名类候选。
    classes: HashMap<String, Vec<ClassInfo>>,
    /// 类 FQN（小写）→ 类（精确跳转/校验）。
    class_fqns: HashMap<String, ClassInfo>,
    /// 文件 → 它贡献过的 defs 名（重索引换血）。
    defs_by_path: HashMap<String, Vec<String>>,
    /// 文件 → 它贡献过的类 FQN（重索引换血）。
    classes_by_path: HashMap<String, Vec<String>>,
    /// 项目里见过注解类（`@Annotation` / `#[Attribute]`）。
    pub any_annotation: bool,
}

impl FactStore {
    /// 回填一个文件的定义事实（先撤旧账再记新账）。
    pub fn record_defs(&mut self, path: &str, entries: Vec<(String, DefFact)>) {
        if let Some(names) = self.defs_by_path.remove(path) {
            for name in names {
                if let Some(list) = self.defs.get_mut(&name) {
                    list.retain(|f| f.owner != path);
                    if list.is_empty() {
                        self.defs.remove(&name);
                    }
                }
            }
        }
        let mut names = Vec::new();
        for (name, fact) in entries {
            let key = name.to_ascii_lowercase();
            if self.defs.len() >= MAX_DEFS && !self.defs.contains_key(&key) {
                continue;
            }
            let entry = self.defs.entry(key.clone()).or_default();
            if entry.len() >= PER_NAME {
                continue;
            }
            entry.push(fact);
            if !names.contains(&key) {
                names.push(key);
            }
        }
        if !names.is_empty() {
            self.defs_by_path.insert(path.to_string(), names);
        }
    }

    /// 回填一个文件的类注册（先撤旧账再记新账）。
    pub fn record_classes(&mut self, path: &str, entries: Vec<ClassInfo>) {
        if let Some(fqns) = self.classes_by_path.remove(path) {
            for fqn in fqns {
                if let Some(info) = self.class_fqns.remove(&fqn) {
                    let short = short_lower(&info.fqn);
                    if let Some(list) = self.classes.get_mut(&short) {
                        list.retain(|c| c.fqn.to_ascii_lowercase() != fqn);
                        if list.is_empty() {
                            self.classes.remove(&short);
                        }
                    }
                }
            }
        }
        let mut fqns = Vec::new();
        for info in entries {
            let fqn_key = info.fqn.to_ascii_lowercase();
            if self.class_fqns.len() >= MAX_CLASSES && !self.class_fqns.contains_key(&fqn_key) {
                continue;
            }
            self.any_annotation |= info.is_annotation;
            let short = short_lower(&info.fqn);
            self.classes.entry(short).or_default().push(info.clone());
            self.class_fqns.insert(fqn_key.clone(), info);
            fqns.push(fqn_key);
        }
        if !fqns.is_empty() {
            self.classes_by_path.insert(path.to_string(), fqns);
        }
    }

    /// 取定义事实（宽松：preferred 匹配容器短名，不匹配则回退首个——同旧 `find_hits`）。
    pub fn find_def(&self, name: &str, preferred: Option<&str>) -> Option<DefFact> {
        let list = self.defs.get(&name.to_ascii_lowercase())?;
        pick(list, preferred, false)
    }

    /// 取定义事实（严格：与旧 `userland_deprecated` 的容器匹配一致，绝不误报）。
    pub fn find_def_strict(&self, name: &str, preferred: Option<&str>) -> Option<DefFact> {
        let list = self.defs.get(&name.to_ascii_lowercase())?;
        pick(list, preferred, true)
    }

    /// 同名全部定义事实（源码卡多实现展示用）。
    pub fn defs_of(&self, name: &str) -> Vec<DefFact> {
        self.defs.get(&name.to_ascii_lowercase()).cloned().unwrap_or_default()
    }

    /// 类短名候选列表（补全/消歧用）。
    pub fn classes_named(&self, name: &str) -> Vec<ClassInfo> {
        self.classes.get(&name.to_ascii_lowercase()).cloned().unwrap_or_default()
    }

    /// 前缀扫类（`@` 注解补全 / 类名补全）：短名或 FQN 前缀命中。
    pub fn classes_by_prefix(&self, prefix: &str, limit: usize) -> Vec<ClassInfo> {
        let want = prefix.to_ascii_lowercase();
        if want.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (short, list) in &self.classes {
            if short.starts_with(&want)
                || list.iter().any(|c| c.fqn.to_ascii_lowercase().starts_with(&want))
            {
                for info in list {
                    out.push(info.clone());
                    if out.len() >= limit {
                        return out;
                    }
                }
            }
        }
        out
    }

    /// 前缀扫定义名（函数/方法名补全）。
    pub fn defs_by_prefix(&self, prefix: &str, limit: usize) -> Vec<(String, Option<String>, String)> {
        let want = prefix.to_ascii_lowercase();
        if want.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (name, list) in &self.defs {
            if !name.starts_with(&want) {
                continue;
            }
            if let Some(fact) = list.first() {
                let doc = fact
                    .definition
                    .doc
                    .as_ref()
                    .map(|d| d.summary.clone())
                    .unwrap_or_default();
                out.push((name.clone(), fact.container.clone(), doc));
                if out.len() >= limit {
                    return out;
                }
            }
        }
        out
    }
}

/// 容器匹配：preferred 命中容器短名或原样；严格模式下裸函数只认 `container.is_none()`。
fn pick(list: &[DefFact], preferred: Option<&str>, strict: bool) -> Option<DefFact> {
    match preferred {
        Some(p) => {
            let matched = list.iter().filter(|f| {
                f.container
                    .as_deref()
                    .map(|c| crate::parse::receiver::short_name(c).eq_ignore_ascii_case(p) || c.eq_ignore_ascii_case(p))
                    .unwrap_or(false)
            });
            let hit = matched.into_iter().next();
            if hit.is_some() {
                return hit.cloned();
            }
            if strict {
                None
            } else {
                list.first().cloned()
            }
        }
        None => {
            if strict {
                list.iter().find(|f| f.container.is_none()).cloned()
            } else {
                list.first().cloned()
            }
        }
    }
}

/// 类短名（小写）：FQN 取末段。
fn short_lower(fqn: &str) -> String {
    crate::parse::php_scan::short_name(fqn).to_ascii_lowercase()
}
