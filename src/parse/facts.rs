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
    /// `enum` 声明（0.6.0）：枚举方法（cases/from/tryFrom）按类族命中。
    pub is_enum: bool,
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
    /// 文件 → 命名空间（小写，按需匹配用）。
    file_namespaces: HashMap<String, String>,
    /// 项目里见过注解类（`@Annotation` / `#[Attribute]`）。
    pub any_annotation: bool,
    /// defs 键插入顺序（FIFO 淘汰用）：按需解析在表满时顶掉最旧的键，
    /// 绝不丢弃用户正悬停的符号（0.5.27 实测：32k 文件项目索引灌满 16384 键后
    /// 所有按需解析被静默丢弃 = 「很多常量函数方法都没有卡片」的真凶）。
    defs_order: Vec<String>,
    /// classes 键插入顺序（同上，FIFO 淘汰用）。
    classes_order: Vec<String>,
}

impl FactStore {
    /// 移除一个文件贡献的全部事实与类（增量更新基础：文件变更事件后调用，
    /// 下次悬停/打开按需重建——「新增或者文件变更更新对应索引」）。
    pub fn remove_file(&mut self, path: &str) {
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
    }

    /// 导出全部定义事实（持久化用）：(名, 事实) 列表，按插入顺序近似（FIFO 序）。
    pub fn export_defs(&self) -> Vec<(String, DefFact)> {
        let mut out = Vec::new();
        for key in &self.defs_order {
            if let Some(list) = self.defs.get(key) {
                for fact in list {
                    out.push((key.clone(), fact.clone()));
                }
            }
        }
        // order 表外的键（理论不该有）兜底导出
        for (key, list) in &self.defs {
            if !self.defs_order.contains(key) {
                for fact in list {
                    out.push((key.clone(), fact.clone()));
                }
            }
        }
        out
    }

    /// 导出全部类（持久化用）。
    pub fn export_classes(&self) -> Vec<ClassInfo> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for list in self.classes.values() {
            for info in list {
                if seen.insert(info.fqn.to_ascii_lowercase()) {
                    out.push(info.clone());
                }
            }
        }
        out
    }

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
            let is_new_key = !self.defs.contains_key(&key);
            let entry = self.defs.entry(key.clone()).or_default();
            if entry.len() >= PER_NAME {
                continue;
            }
            entry.push(fact);
            if is_new_key {
                self.defs_order.push(key.clone());
            }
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
            let is_new_key = !self.classes.contains_key(&short);
            self.classes.entry(short.clone()).or_default().push(info.clone());
            self.class_fqns.insert(fqn_key.clone(), info);
            if is_new_key {
                self.classes_order.push(short.clone());
            }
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

    /// 记录文件的命名空间（小写）。
    #[allow(dead_code)]
    pub fn record_namespace(&mut self, path: &str, namespace: &str) {
        self.file_namespaces.insert(path.to_string(), namespace.to_ascii_lowercase());
    }

    /// 按命名空间前缀找文件路径（按需匹配用）。
    #[allow(dead_code)]
    pub fn paths_with_namespace_prefix(&self, ns_prefix: &str) -> Vec<String> {
        let want = ns_prefix.to_ascii_lowercase();
        self.file_namespaces
            .iter()
            .filter(|(_, ns)| ns.starts_with(&want) || want.starts_with(ns.as_str()))
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// 按需解析入表（悬停触发的同文件抽取 / PSR-4 定向读 / autoload.files 抽取）：
    /// **绝不因上限丢弃**——用户正看着的符号必须有卡；表满时按 FIFO 顶掉最旧的键。
    /// 上限（[`MAX_DEFS`]）只约束索引期批量灌入（[`record_defs`]）。
    pub fn merge_defs(&mut self, path: &str, entries: Vec<(String, DefFact)>) {
        let mut added: Vec<String> = Vec::new();
        for (name, fact) in entries {
            let key = name.to_ascii_lowercase();
            let is_new_key = !self.defs.contains_key(&key);
            let entry = self.defs.entry(key.clone()).or_default();
            if entry
                .iter()
                .any(|f| f.owner == fact.owner && f.range.start == fact.range.start)
            {
                continue;
            }
            if entry.len() >= PER_NAME {
                // 同名候选过多：顶掉最旧一条，保留最新解析。
                entry.remove(0);
            }
            entry.push(fact);
            if is_new_key {
                self.defs_order.push(key.clone());
            }
            if !added.contains(&key) {
                added.push(key.clone());
            }
            // 表满：淘汰最早插入的键（绝不淘汰本次刚插入的键）。
            while self.defs.len() > MAX_DEFS && self.defs_order.len() > 1 {
                let oldest = self.defs_order.remove(0);
                if oldest != key {
                    self.defs.remove(&oldest);
                }
            }
        }
        if added.is_empty() {
            return;
        }
        let names = self.defs_by_path.entry(path.to_string()).or_default();
        for key in added {
            if !names.contains(&key) {
                names.push(key);
            }
        }
    }

    /// 按需解析的类注册（同 [`merge_defs`] 的纪律：绝不上限丢弃，FIFO 淘汰）。
    /// 索引期批量注册走 [`record_classes`]（保留「表满丢新」的批量语义）。
    pub fn merge_classes(&mut self, path: &str, entries: Vec<ClassInfo>) {
        let mut fqns = Vec::new();
        for info in entries {
            let fqn_key = info.fqn.to_ascii_lowercase();
            let short = short_lower(&info.fqn);
            let is_new_key = !self.classes.contains_key(&short);
            self.any_annotation |= info.is_annotation;
            let entry = self.classes.entry(short.clone()).or_default();
            if !entry.iter().any(|c| c.fqn.eq_ignore_ascii_case(&info.fqn)) {
                if entry.len() >= PER_NAME {
                    entry.remove(0);
                }
                entry.push(info.clone());
            }
            self.class_fqns.insert(fqn_key.clone(), info);
            if is_new_key {
                self.classes_order.push(short.clone());
            }
            fqns.push(fqn_key);
            while self.classes.len() > MAX_CLASSES && self.classes_order.len() > 1 {
                let oldest = self.classes_order.remove(0);
                if oldest != short
                    && let Some(list) = self.classes.remove(&oldest)
                {
                    for c in list {
                        self.class_fqns.remove(&c.fqn.to_ascii_lowercase());
                    }
                }
            }
        }
        if !fqns.is_empty() {
            let names = self.classes_by_path.entry(path.to_string()).or_default();
            for fqn in fqns {
                if !names.contains(&fqn) {
                    names.push(fqn);
                }
            }
        }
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
