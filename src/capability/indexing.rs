//! `DocumentIndexer`：把源码的定义/引用/别名边交给宿主项目图，
//! 同时回填本地反向图（[`crate::app::NavStore`]），hover 用法段即时首屏。
//!
//! 宿主校验（超限整包拒收）：defs+refs ≤ 4096、aliases ≤ 256、键 ≤ 1024 字节、
//! 输出字节 ≤ 2MB——这里防御性截断，绝不贴线。

use openidea_plugin::host;
use openidea_plugin::indexing::{Document, DocumentIndexer, Edges};

use crate::app::{ChinesePhpDocument, UsageSample};
use crate::parse::facts::{ClassInfo, DefFact};
use crate::parse::nav_edges;
use crate::support::text::byte_range;

/// 单文件防御上限（病态文件兜底；正常文件远达不到）。
const MAX_ANCHORS: usize = 2048;
/// 别名上限（宿主 256）。
const MAX_ALIASES: usize = 240;
/// vendor 侧关联预算：小项目 vendor 全量进图；大项目 vendor 封顶后归零，
/// 把宿主 20 万关联总帽让给用户自己的代码——**快速定位（调用点引用）优先**：
/// 跳转靠的是引用锚点，砍引用 = 伤跳转首屏（宿主 navigation_at 按光标锚点查）。
const VENDOR_ASSOC_BUDGET: usize = 40_000;
/// 打开中文件的每文件引用上限（跳转弹药全量保留）。
const REFS_OPEN_FILE: usize = 256;
/// 参与 vendor 预算判定的路径片段（Composer 依赖目录）。
fn is_vendor_path(path: &str) -> bool {
    let p = path.replace('\\', "/");
    p.contains("/vendor/") || p.ends_with("/vendor")
}
/// 行文本展示宽度（与用法卡片一致）。
const LINE_WIDTH: usize = 120;

impl DocumentIndexer for ChinesePhpDocument {
    fn index(&mut self, doc: &Document) -> Edges {
        // 冷热分流（0.5.28 用户方案2 + 成熟 IDE 惯例：Intelephense 按需、PhpStorm 轻索引）：
        // **未打开的文件零文本扫描**——打开 IDE 不再出现「索引中…20005 份」的全项目扫描风暴。
        // 冷文件的跳转/悬停由宿主项目图快照 + 悬停按需解析（PSR-4/convention 定向读单文件）承担；
        // 只有「当前打开展示窗口」里的文件才建立完整索引（全量边 + 事实 + 定义卡 + 用法样例）。
        let is_open = self.hot_files.borrow().contains(&doc.path);
        if !is_open {
            return Edges {
                definitions: Vec::new(),
                references: Vec::new(),
                aliases: Vec::new(),
                markers: Vec::new(),
            };
        }
        let mut map = nav_edges::edges_for(&doc.text, &doc.symbols);

        // 引用预算按「是否打开」倾斜：打开中的文件全量（跳转弹药），其余克制——
        // 0.5.24 实测：无上限的引用把 20 万总帽撑爆，排在后面的自家服务类
        // 整份被宿主拒收（日志 code/extend/service 一整排 skip）。
        let ref_cap = REFS_OPEN_FILE;
        if map.references.len() > ref_cap {
            map.references.truncate(ref_cap);
        }

        // vendor 自适应预算：只影响第三方库的首屏数据，用户自己的代码永不降档
        //（快速定位是基础功能：调用点引用 = 跳转弹药，0.5.22 起应用侧不设引用帽）。
        if is_vendor_path(&doc.path) {
            let own = map.definitions.len() + map.references.len() + map.aliases.len();
            if self.vendor_assoc.get() >= VENDOR_ASSOC_BUDGET {
                map.definitions.clear();
                map.references.clear();
                map.aliases.clear();
            } else {
                self.vendor_assoc.set(self.vendor_assoc.get().saturating_add(own));
            }
        }

        // 防御性截断：先保定义，再截引用；别名单独限量。
        let overflow = map
            .definitions
            .len()
            .saturating_add(map.references.len())
            .saturating_sub(MAX_ANCHORS);
        if overflow > 0 {
            let keep = map.references.len().saturating_sub(overflow);
            map.references.truncate(keep);
            let still = map
                .definitions
                .len()
                .saturating_add(map.references.len())
                .saturating_sub(MAX_ANCHORS);
            if still > 0 {
                let keep = map.definitions.len().saturating_sub(still);
                map.definitions.truncate(keep);
            }
        }
        map.aliases.truncate(MAX_ALIASES);

        // 回填本地反向图（行文本索引时抓，hover 展示不再读文件）。
        let lines: Vec<&str> = doc.text.split('\n').collect();
        let sample = |range: &openidea_plugin::Range| -> UsageSample {
            let idx = range.start.line as usize;
            let raw = lines.get(idx).copied().unwrap_or_default().trim_end_matches('\r').trim();
            UsageSample {
                path: doc.path.clone(),
                line_no: range.start.line + 1,
                line: truncate_line(raw),
            }
        };
        let defs = map
            .definitions
            .iter()
            .map(|(key, range)| (key.clone(), sample(range)))
            .collect();
        let refs = map
            .references
            .iter()
            .map(|(key, range)| (key.clone(), sample(range)))
            .collect();
        self.record_nav(&doc.path, defs, refs);
        self.record_def_cards(doc);
        // 注意：索引回调只做纯内存操作（0.5.28 踩坑录——回调内调宿主 API 曾致宿主崩溃）。
        // 标记刷新由事件路径（FileOpened/FileSaved → invalidate_file）承担。
        // 状态栏透明化：索引进度计数（status_sync 1s 节流，回调内至多每秒一次 UI 写）。
        self.indexed_docs.set(self.indexed_docs.get().wrapping_add(1));
        self.last_index_at.set(Some(std::time::Instant::now()));
        self.status_sync(false);

        let to_anchor = |(key, range): (String, openidea_plugin::Range)| openidea_plugin::indexing::Anchor { key, range };
        Edges {
            definitions: map.definitions.into_iter().map(to_anchor).collect(),
            references: map.references.into_iter().map(to_anchor).collect(),
            aliases: map
                .aliases
                .into_iter()
                .map(|(prefix, target)| openidea_plugin::indexing::Alias { prefix, target })
                .collect(),
            markers: Vec::new(),
        }
    }
}

impl ChinesePhpDocument {
    /// 项目根（缓存每实例一次）：索引期渲染「来源」相对路径用。
    fn project_root_for(&self, doc_path: &str) -> String {
        if let Some(root) = self.cached_root.borrow().clone() {
            return root;
        }
        let root = crate::content::source::locate_project(&host::projects().unwrap_or_default(), doc_path)
            .and_then(|p| p.root().ok())
            .unwrap_or_default();
        *self.cached_root.borrow_mut() = Some(root.clone());
        root
    }

    /// 索引期预渲染定义卡：跨文件 hover 首见即完整（消除冷缓存降级）。
    /// 本文件定义的函数/方法就地抽签名与 docblock，渲染成与远程路径同布局的卡片。
    fn record_def_cards(&mut self, doc: &Document) {
        // fuel 安全：>256KB 的文件不预提取（hover 回落缓存/后台补）。
        // 0.5.26 起每个定义都预渲染：窗口截取（符号周围 2KB）代替全文件扫，
        // 单文件成本 O(字节) 而非 O(符号×字节)——首悬完整性与 fuel 两全。
        if doc.text.len() > crate::app::LARGE_FILE_BYTES {
            return;
        }
        let mut cards: Vec<(String, String)> = Vec::new();
        let mut defs: Vec<(String, DefFact)> = Vec::new();
        let scan = crate::parse::php_scan::scan(&doc.text);
        let root = self.project_root_for(&doc.path);
        let relative = doc
            .path
            .strip_prefix(&root)
            .unwrap_or(&doc.path)
            .trim_start_matches(['/', '\\'])
            .to_string();
        let mut seen = std::collections::HashSet::new();
        for symbol in &doc.symbols {
            let kind = symbol.kind.to_ascii_lowercase();
            if !matches!(
                kind.as_str(),
                "function" | "method" | "constructor" | "const" | "constant" | "class" | "interface" | "trait" | "enum"
            ) {
                continue;
            }
            if !seen.insert(symbol.name.clone()) {
                continue;
            }
            if cards.len() >= 64 {
                break;
            }
            // 优先按符号位置整行提取（确定、无窗口错位）；宿主偏移语义不符时
            // 回退窗口扫描（符号近旁 2KB）。
            let name_offset = openidea_plugin::text::offset(&doc.text, symbol.range.start);
            let definition = name_offset
                .and_then(|off| {
                    crate::parse::source_docs::extract_definition_at(&doc.text, off, symbol.name.len())
                })
                .or_else(|| {
                    let start = name_offset.unwrap_or(0).saturating_sub(2048);
                    let end = openidea_plugin::text::offset(&doc.text, symbol.range.end)
                        .unwrap_or(doc.text.len())
                        .saturating_add(2048)
                        .min(doc.text.len());
                    let window = doc.text.get(start..end).unwrap_or(&doc.text);
                    crate::parse::source_docs::extract_definition_for(window, &symbol.name, "php")
                });
            let Some(definition) = definition else {
                continue;
            };
            let key = match kind.as_str() {
                "function" | "class" | "interface" | "trait" | "enum" => {
                    crate::parse::nav_edges::class_key(&symbol.name, &scan)
                }
                "const" | "constant" => match symbol.container.as_deref().filter(|c| !c.is_empty()) {
                    Some(container) => format!(
                        "{}#{}",
                        crate::parse::nav_edges::class_key(container, &scan),
                        symbol.name
                    ),
                    None => crate::parse::nav_edges::class_key(&symbol.name, &scan),
                },
                _ => format!(
                    "{}#{}",
                    crate::parse::nav_edges::class_key(
                        symbol.container.as_deref().unwrap_or_default(),
                        &scan
                    ),
                    symbol.name
                ),
            };
            if key.is_empty() {
                continue;
            }
            let card = crate::content::card::render_source_block(
                &symbol.container,
                &definition,
                &relative,
                &doc.path,
                "php",
                Some(symbol.range.start.line),
            );
            cards.push((key, card));
            defs.push((
                symbol.name.clone(),
                DefFact {
                    owner: doc.path.clone(),
                    container: symbol.container.clone(),
                    path: doc.path.clone(),
                    relative: relative.clone(),
                    range: symbol.range,
                    definition,
                },
            ));
        }
        self.nav.borrow_mut().record_cards(&doc.path, cards);
        // 类注册：php_scan 的 ClassDecl + 命名空间即 FQN；注解类顺带点亮门槛。
        let mut classes: Vec<ClassInfo> = Vec::new();
        for class in &scan.classes {
            if classes.len() >= 64 {
                break;
            }
            let fqn = match scan.namespace.as_deref().filter(|ns| !ns.is_empty()) {
                Some(ns) => format!("{ns}\\{}", class.name),
                None => class.name.clone(),
            };
            classes.push(ClassInfo {
                fqn,
                path: doc.path.clone(),
                range: byte_range(&doc.text, class.name_at, class.name_at + class.name.len()),
                doc: class.doc.clone(),
                is_annotation: class.is_annotation,
                is_enum: class.is_enum,
            });
        }
        self.facts.borrow_mut().record_defs(&doc.path, defs);
        self.facts.borrow_mut().record_classes(&doc.path, classes);
        self.facts_dirty.set(true);
    }
}

/// 行文本展示：截断、反引号转义（与 [`crate::content::usages`] 卡片一致）。
fn truncate_line(line: &str) -> String {
    let line = line.replace('`', "'");
    if line.chars().count() <= LINE_WIDTH {
        return line;
    }
    let cut: String = line.chars().take(LINE_WIDTH - 1).collect();
    format!("{cut}…")
}


#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::indexing::Symbol;
    use openidea_plugin::{Position, Range as Rng};

    fn range(line: u32) -> Rng {
        Rng { start: Position::new(line, 0), end: Position::new(line, 1) }
    }

    fn doc(text: &str) -> Document {
        Document {
            path: "/project/a.php".into(),
            text: text.to_string(),
            symbols: vec![
                Symbol { name: "helper".into(), kind: "function".into(), container: None, range: range(1) },
            ],
        }
    }

    #[test]
    fn index_cold_file_does_zero_work() {
        // 冷热分流契约（0.5.28）：未打开的文件零文本扫描、零事实、零「索引中」状态——
        // 打开 IDE 不再出现全项目扫描风暴（用户实测「都在扫描文件」的根治）。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        let d = doc("<?php\nfunction helper() {}\nhelper(1);\nhelper(2);\n");
        let edges = app.index(&d);
        assert!(edges.definitions.is_empty() && edges.references.is_empty() && edges.aliases.is_empty(),
            "冷文件必须返回空边：{:?}", edges.definitions);
        assert!(app.nav.borrow().samples_for_name("helper", 24).is_empty(), "冷文件不回填用法样例");
        assert!(app.facts.borrow().defs_of("helper").is_empty(), "冷文件不抽事实");
        assert!(app.last_index_at.get().is_none(), "冷文件不得触发「索引中」状态栏");
    }

    #[test]
    fn index_fills_nav_graph_with_line_text() {
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        app.mark_hot("/project/a.php"); // 打开中的文件才建立完整索引
        let d = doc("<?php\nfunction helper() {}\nhelper(1);\nhelper(2);\n");
        let edges = app.index(&d);
        assert!(edges.definitions.iter().any(|a| a.key == "helper"), "{:?}", edges.definitions);
        assert!(edges.references.iter().any(|a| a.key == "helper"), "{:?}", edges.references);
        assert!(edges.markers.is_empty());
        // 反向图：裸名可反查，行文本已存（hover 不再读文件）。
        let samples = app.nav.borrow().samples_for_name("helper", 24);
        assert!(samples.iter().any(|s| s.line == "helper(1);"), "{samples:?}");
        assert!(samples.iter().any(|s| s.line_no == 3), "{samples:?}");
        assert!(app.last_index_at.get().is_some(), "热文件索引应更新状态栏时间");
    }

    #[test]
    fn index_caps_anchors_and_aliases() {
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        app.mark_hot("/project/big.php");
        let mut symbols = Vec::new();
        for i in 0..3000 {
            symbols.push(Symbol {
                name: format!("f{i}"),
                kind: "function".into(),
                container: None,
                range: range(0),
            });
        }
        let mut text = String::from("<?php\n");
        for i in 0..3000 {
            text.push_str(&format!("f{i}();\n"));
        }
        let d = Document { path: "/project/big.php".into(), text, symbols };
        let edges = app.index(&d);
        assert!(edges.definitions.len() + edges.references.len() <= MAX_ANCHORS, "{}", edges.definitions.len() + edges.references.len());
        assert!(edges.aliases.len() <= MAX_ALIASES);
    }

    #[test]
    fn nav_hot_file_preserves_call_sites() {
        // 快速定位是基础功能：跳转靠「调用点引用锚点」。打开中的文件全量保留；
        // 冷文件零工作（IDE 原生导航 + 宿主快照兜底——用户方案2「正常只读 ide 索引」）。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        let mut text = String::from("<?php\n");
        for i in 0..100 {
            text.push_str(&format!("fn_{i}();\n"));
        }
        for i in 0..100 {
            text.push_str(&format!("helper_{i}(); strlen($x); array_map($f, $a);\n"));
        }
        let d = Document { path: "/project/app.php".into(), text: text.clone(), symbols: Vec::new() };
        // 冷文件：零工作
        let edges = app.index(&d);
        assert!(edges.references.is_empty(), "冷文件零引用");
        // 打开中文件：200 个项目调用全保（跳转弹药），300 个内置仍全剔
        app.mark_hot("/project/app.php");
        let edges = app.index(&d);
        assert_eq!(edges.references.len(), 200, "打开文件调用点引用必须全保：{}", edges.references.len());
        assert!(
            edges.references.iter().all(|a| !crate::content::docs::is_builtin(a.key.rsplit('\\').next().unwrap_or(a.key.as_str()))),
            "{:?}",
            edges.references
        );

        // vendor 预算内正常进图；超预算后归零（用户代码的预算优先）——仅对打开文件生效
        app.mark_hot("/project/vendor/lib.php");
        let v = Document {
            path: "/project/vendor/lib.php".into(),
            text: "<?php\nfunction vf() { inner(); }\n".into(),
            symbols: Vec::new(),
        };
        let edges = app.index(&v);
        assert!(!edges.definitions.is_empty() || !edges.references.is_empty(), "预算内 vendor 正常进图");
        app.vendor_assoc.set(VENDOR_ASSOC_BUDGET);
        let edges = app.index(&v);
        assert!(edges.definitions.is_empty() && edges.references.is_empty() && edges.aliases.is_empty(), "超预算 vendor 归零");
    }

    #[test]
    fn repeated_index_cycles_are_deterministic_and_bounded() {
        // 本机多跑几轮的契约（0.5.25 闪退教训）：同一文档反复索引必须
        // 结果确定、无递增性错误；索引回调里禁用 open_editors（commands/events only）。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        app.mark_hot("/project/a.php");
        let text = "<?php\n/** 提交。 */\nfunction submit() {}\nclass S { /** 跑。 */\nfunction run() {} }\nsubmit();\nsubmit();\n";
        let d = Document {
            path: "/project/a.php".into(),
            text: text.into(),
            symbols: vec![
                Symbol { name: "submit".into(), kind: "function".into(), container: None, range: range(2) },
                Symbol { name: "run".into(), kind: "method".into(), container: Some("S".into()), range: range(4) },
            ],
        };
        let mut first: Option<(usize, usize, usize)> = None;
        for _ in 0..50 {
            let edges = app.index(&d);
            let now = (edges.definitions.len(), edges.references.len(), edges.aliases.len());
            match first {
                None => first = Some(now),
                Some(want) => assert_eq!(now, want, "重复索引必须确定"),
            }
        }
        // 预渲染卡同文件换血：反复索引不得累积（50 次后仍是 ≤8 张）
        let cards = app.nav.borrow().card_for_keys(&["submit".to_string()]);
        assert!(cards.is_some(), "定义卡应在位");
        assert!(app.nav.borrow().card_by_unique_suffix("#run").is_some(), "方法键走 # 后缀");
    }

    #[test]
    fn prerender_covers_all_defs_with_window_extraction() {
        // 首悬完整性优化（0.5.26）：打开中的文件每个定义都预渲染，不再只有 8 张卡。
        let _mock = openidea_plugin::mock::MockHost::install();
        let mut app = ChinesePhpDocument::default();
        app.mark_hot("/project/a.php");
        let mut text = String::from("<?php\n/** 编号。 */\nfunction no0() {}\n");
        let mut symbols = vec![Symbol { name: "no0".into(), kind: "function".into(), container: None, range: range(2) }];
        for i in 1..12 {
            text.push_str(&format!("/** 编号{i}。 */\nfunction no{i}() {{}}\n"));
            symbols.push(Symbol {
                name: format!("no{i}"),
                kind: "function".into(),
                container: None,
                range: range(2 + (i as u32) * 2),
            });
        }
        let d = Document { path: "/project/a.php".into(), text: text.clone(), symbols };
        app.index(&d);
        let nav = app.nav.borrow();
        for i in 0..12 {
            let key = format!("no{i}");
            assert!(nav.card_for_keys(std::slice::from_ref(&key)).is_some(), "no{i} 应有预渲染卡");
        }
    }

    #[test]
    fn hot_files_are_capped() {
        let app = ChinesePhpDocument::default();
        for i in 0..300 {
            app.mark_hot(&format!("/project/f{i}.php"));
        }
        assert!(app.hot_files.borrow().len() <= 256, "{}", app.hot_files.borrow().len());
    }

    #[test]
    fn truncate_line_caps_width_and_backticks() {
        assert_eq!(truncate_line("a`b"), "a'b");
        let long: String = "x".repeat(200);
        assert!(truncate_line(&long).chars().count() <= LINE_WIDTH);
    }
}
