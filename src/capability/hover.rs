//! 悬浮编排：注解卡片优先，其次内置函数/常量、超全局，最后源码卡片。

use openidea_plugin::hover::{Document, Hover, HoverProvider};
use openidea_plugin::{Position, Range, text};

use crate::app::{ChinesePhpDocument, MAX_DOCUMENT, PHP_KEYWORDS};
use crate::parse::call;
use crate::content::docs;
use crate::parse::php_scan;
use crate::parse::receiver;
use crate::support::text::byte_before_dollar;

impl ChinesePhpDocument {
    /// `parent::method(` 的接收者类：不猜运行时类型，但按所在类的父类链解析——
    /// 当前文件里有 extends/implements/trait use 声明时取第一个父类作消歧依据。
    pub(crate) fn parent_call_preferred(&self, doc: &Document, word: &call::Call) -> Option<String> {
        let before = doc.text.get(..word.start)?.trim_end();
        if !before.ends_with("parent::") {
            return None;
        }
        let class = receiver::enclosing_class(&doc.text, word.start)?;
        let scan = self.cached_scan(doc);
        scan.classes
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(&class))
            .and_then(|c| c.parents.first())
            .map(|p| receiver::short_name(p).to_string())
    }

    /// 注解悬停卡片：FQN、所在文件与 docblock 摘要。
    pub(crate) fn annotation_hover(&self, doc: &Document, at: Position) -> Option<Hover> {
        let cursor = text::offset(&doc.text, at)?;
        // 廉价前置：不在 docblock 内就跳过全文扫描（常量/方法热路径）
        if !php_scan::cursor_in_docblock(&doc.text, cursor) {
            return None;
        }
        let file = self.cached_scan(doc);
        let (annotation, arg) = php_scan::tag_and_arg_at(&file, &doc.text, cursor)?;
        if let Some(arg) = arg {
            let key = arg.key.clone().unwrap_or_else(|| "argument".to_string());
            let mut md = format!("**PHP 注解** `@{}` — 参数 `{}` = `{}`", annotation.name, key, arg.value);
            match self.annotation_arg_target(doc, &file, &arg) {
                Some(loc) => {
                    md.push_str("\n\n→ `");
                    md.push_str(&loc.path);
                    md.push('\u{60}');
                }
                None => md.push_str("\n\n未找到该值的定义。"),
            }
            return Some(Hover::new(md));
        }
        let fqn = php_scan::resolve(&annotation.name, &file)?;
        let short = php_scan::short_name(&fqn).to_string();
        let fallback = crate::app::short_fallback_allowed(&annotation.name, &file);
        match self.class_info_cached(&doc.path, &short, Some(&fqn), fallback) {
            Some(info) => {
                let mut md = format!("**PHP 注解** `{}`\n\n{}", info.fqn, info.path);
                if !info.doc.is_empty() {
                    md.push_str("\n\n---\n\n");
                    md.push_str(&info.doc);
                }
                Some(Hover::new(md))
            }
            None => Some(Hover::new(format!("`@{fqn}`\n\nPHP 注解 — 项目中没有同名注解类。"))),
        }
    }

    /// 源码卡片三级回退：项目符号卡 → 变量类型定义卡 → 文件内定义卡。
    pub(crate) fn source_card(&self, doc: &Document, word: &call::Call, language: &str) -> Option<String> {
        // a) 项目符号索引卡片（含 $x-> / Foo:: 接收者消歧）。
        let preferred = receiver::receiver_before(&doc.text, word.start)
            .and_then(|it| receiver::resolve_class(&doc.text, word.start, &it))
            .or_else(|| self.parent_call_preferred(doc, word));
        // 变量词不走项目符号路径（路径 b/c 专责）；也避免垃圾名字入队。
        if crate::support::text::byte_before_dollar(&doc.text, word.start) {
            // fall through 到 b/c
        } else {
        // a0) 索引期预渲染的定义卡：跨文件 hover 首见即完整（零远程、零降级）。
        if language == "php" {
            let scan = self.cached_scan(doc);
            let mut keys = Vec::new();
            if let Some(pref) = &preferred {
                keys.push(format!(
                    "{}#{}",
                    crate::parse::nav_edges::class_key(pref, &scan),
                    word.name
                ));
            }
            keys.push(crate::parse::nav_edges::class_key(&word.name, &scan));
            {
                let nav = self.nav.borrow();
                if let Some(card) = nav.card_for_keys(&keys) {
                    return Some(card);
                }
                // 跨命名空间 FQN 类型提示会把接收者截成短名拼错键：唯一
                // `#name` 后缀命中时补刀（歧义则宁缺——错类卡比空白更糟）。
                if let Some(card) = nav.card_by_unique_suffix(&format!("#{}", word.name)) {
                    return Some(card);
                }
            }
        }
        if let Some(card) = self.source_hover_cached(&doc.path, &word.name, preferred.as_deref(), language, &doc.text) {
            return Some(card);
        }
        }
        // b) 变量 → 类型定义卡片：$this/self 所在类，或类型提示/赋值解析出的类。
        let is_variable = language != "php" || byte_before_dollar(&doc.text, word.start);
        let lowered = word.name.to_ascii_lowercase();
        let this_like = matches!(lowered.as_str(), "this" | "self" | "static");
        let resolved = if this_like {
            receiver::resolve_class(&doc.text, word.start, &receiver::Receiver::This)
        } else if is_variable {
            receiver::resolve_class(&doc.text, word.start, &receiver::Receiver::Variable(word.name.clone()))
        } else {
            None
        };
        let container = resolved.clone().filter(|c| !c.eq_ignore_ascii_case(&word.name));
        if let Some(class) = &resolved
            && !class.eq_ignore_ascii_case(&word.name)
                && let Some(card) = self.source_hover_cached(&doc.path, class, Some(class.as_str()), language, &doc.text) {
                    return Some(card);
                }
        // c) 文件内定义卡片（解析出的类型降级为卡片头部标注）。
        // 大文件跳过（预渲染卡已覆盖已索引定义）。
        if language == "php" && doc.text.len() > crate::app::LARGE_FILE_BYTES {
            return None;
        }
        if crate::support::text::byte_before_dollar(&doc.text, word.start) {
            // 变量词：先试同文件的属性/参数声明（`function f(string $name)` 悬停
            // `$name` 出声明卡）；纯局部变量没有声明概念，静默放弃——
            // extract_one_symbol 有 512KB 扫描窗与每符号缓存，代价与普通悬停同级。
            if language == "php" && self.extract_one_symbol(&word.name, &doc.path, &doc.text) {
                let hits = self.facts.borrow().defs_of(&word.name);
                if let Some(fact) = hits.first() {
                    return Some(crate::content::card::render_source_block(
                        &fact.container,
                        &fact.definition,
                        &fact.relative,
                        &fact.path,
                        language,
                        Some(fact.range.start.line),
                    ));
                }
            }
            return None;
        }
        // 掩码走缓存：全文定义扫描每次悬停都要掩码一遍，同文本只该算一次。
        let definition = if language == "php" {
            let masked = self.cached_masked(&doc.text);
            crate::parse::source_docs::extract_definition_for_masked(&doc.text, &masked, &word.name, language)?
        } else {
            crate::parse::source_docs::extract_definition_for(&doc.text, &word.name, language)?
        };
        Some(crate::content::card::render_source_block(&container, &definition, &doc.path, &doc.path, language, None))
    }
}

/// Blade 模板判定：语言 id 为 blade，或路径以 .blade.php 结尾。
fn is_blade(doc: &Document) -> bool {
    doc.language == "blade" || doc.path.ends_with(".blade.php")
}

/// 包含 `offset` 的 PHP 代码块：`<?php … ?>` 或 `<?= … ?>`。
/// 返回（块内容起始字节偏移, 块内文本）。光标落在 HTML 区返回 None。
/// 全文用安全切片（`get`）：blade 模板的 HTML 区常含中文，逐字节扫描必须停在字符边界。
fn php_block_at(text: &str, offset: usize) -> Option<(usize, String)> {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        // 找开标签 `<?php` / `<?=`（i 可能落在多字节字符中间，get 为 None 时跳过该字节）
        if bytes.get(i) == Some(&b'<') && bytes.get(i + 1) == Some(&b'?') {
            let Some(rest) = text.get(i..) else {
                i += 1;
                continue;
            };
            let is_echo = rest.starts_with("<?=");
            let is_php = rest.starts_with("<?php")
                && rest.len() > 5
                && bytes.get(i + 5).is_some_and(|b| b.is_ascii_whitespace() || *b == b'\n');
            if !is_echo && !is_php {
                i += 2;
                continue;
            }
            let body_start = if is_echo { i + 3 } else { i + 5 };
            // 找闭合 `?>`；块可延伸到文件尾（blade 里常见无闭合）
            let close = text
                .get(body_start..)
                .and_then(|s| s.find("?>"))
                .map(|p| body_start + p)
                .unwrap_or(bytes.len());
            if offset >= i && offset <= close + 2 {
                return Some((body_start, text.get(body_start..close)?.to_string()));
            }
            i = close.max(i + 2);
        } else {
            i += 1;
        }
    }
    None
}

/// 把文档内字节偏移换成 (line, character)（UTF-16 列，与宿主一致）。
fn position_of(text: &str, offset: usize) -> Position {
    let offset = offset.min(text.len());
    let mut line = 0u32;
    let mut line_start = 0usize;
    for (i, ch) in text.char_indices() {
        if i >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            line_start = i + 1;
        }
    }
    let character = text[line_start..offset.min(text.len())].encode_utf16().count() as u32;
    Position { line, character }
}

impl HoverProvider for ChinesePhpDocument {
    fn hover(&mut self, doc: &Document, at: Position) -> Option<Hover> {
        // Blade 模板（*.blade.php）：光标在 PHP 块内时，把块抽出来按纯 PHP 悬停，
        // 光标落 HTML 区不打扰。块内坐标与原文档不同，结果范围换算回原文档。
        if is_blade(doc) && doc.language != "php" {
            let offset = text::offset(&doc.text, at)?;
            let (block_start, block_text) = php_block_at(&doc.text, offset)?;
            // 块文本不含开标签，PHP 词法器会按 HTML 处理——合成文档补回 `<?php `，
            // 块内偏移相应 +5。
            let synth_text = format!("<?php{block_text}");
            let inner_offset = offset.saturating_sub(block_start) + 5;
            let inner_pos = position_of(&synth_text, inner_offset);
            let synth = Document {
                language: "php".into(),
                text: synth_text.clone(),
                ..doc.clone()
            };
            let hover = self.hover(&synth, inner_pos)?;
            // 范围换算：合成文档的 range 是块内坐标 → 块内字节偏移（去掉补的 5 字节）→ 原文档坐标。
            let shifted = hover.range.map(|r| {
                let s = text::offset(&synth_text, r.start).unwrap_or(5).saturating_sub(5) + block_start;
                let e = text::offset(&synth_text, r.end).unwrap_or(5).saturating_sub(5) + block_start;
                Range { start: position_of(&doc.text, s), end: position_of(&doc.text, e) }
            });
            let mut out = Hover::new(hover.markdown);
            if let Some(r) = shifted {
                out = out.range(r);
            }
            return Some(out);
        }
        // 非 PHP 语言直接交还 IDE 原生能力（LSP hover）。
        if doc.language != "php" { return None; }
        if doc.text.len() > MAX_DOCUMENT { return None; }
        // 光标落在注解上时优先给注解卡片（比函数/符号卡片更具体）。
        if doc.language == "php"
            && let Some(hover) = self.annotation_hover(doc, at) {
                return Some(hover);
            }
        let hide_lsp = self.hide_lsp();
        if doc.language == "php" {
            // 大文件跳过分词（1.3MB 实测分词 5~6ms，wasm 翻倍）：走行/列回退解析，
            // 缓存分词只给中小文件（0.5.27「还是慢」排查）。
            let offset = text::offset(&doc.text, at);
            let analysis = if doc.text.len() > crate::app::LARGE_FILE_BYTES {
                call::analyze(&doc.text, at.line, at.character)
            } else {
                let tokens = self.cached_tokens(doc);
                match offset {
                    Some(off) => call::analyze_at(&doc.text, off, &tokens),
                    None => call::analyze(&doc.text, at.line, at.character),
                }
            };
            if let Some(call) = &analysis.call {
                let usages = self.usages_cached(&doc.path, &call.name);
                if let Some(markdown) = docs::pick_content(
                    &call.name,
                    docs::document_for(&call.name),
                    docs::original_for(&call.name),
                    hide_lsp,
                    docs::is_builtin(&call.name),
                    usages.as_deref(),
                ) {
                    let markdown = crate::app::fit_markdown(markdown);
                    return Some(Hover::new(markdown).range(Range {
                        start: text::position(&doc.text, call.start),
                        end: text::position(&doc.text, call.end),
                    }));
                }
            }
            let word = analysis.word.as_ref()?;
            // 内置常量（大小写敏感）在函数表未命中时兜底。
            if docs::is_constant(&word.name) {
                let usages = self.usages_cached(&doc.path, &word.name);
                if let Some(markdown) = docs::constant_content(&word.name, hide_lsp, usages.as_deref()) {
                    let markdown = crate::app::fit_markdown(markdown);
                    return Some(Hover::new(markdown).range(Range {
                        start: text::position(&doc.text, word.start),
                        end: text::position(&doc.text, word.end),
                    }));
                }
            }
            // 超全局变量（$_SERVER 等）：类型维度简卡 + 项目内用法，不受开关限制。
            if analysis.call.is_none() && byte_before_dollar(&doc.text, word.start)
                && let Some(card) = docs::superglobal_card(&word.name) {
                    let markdown = match self.usages_cached(&doc.path, &word.name) {
                        Some(usages) => format!("{card}\n\n{usages}"),
                        None => card,
                    };
                    let markdown = crate::app::fit_markdown(markdown);
                    return Some(Hover::new(markdown).range(Range {
                        start: text::position(&doc.text, word.start),
                        end: text::position(&doc.text, word.end),
                    }));
                }
            if !hide_lsp { return None; }
            if PHP_KEYWORDS.iter().any(|keyword| word.name.eq_ignore_ascii_case(keyword)) {
                return None;
            }
            return self.hover_to(doc, word, "php");
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::Range;

    fn document(language: &str, source: &str) -> Document {
        Document { language: language.into(), text: source.into(), ..Document::default() }
    }

    #[test]
    fn builtin_construct_empty_gets_chinese_card() {
        // 0.5.24 用户实录：empty 有中译却回退到 LSP 英文卡——关键字护栏挡掉了手册卡。
        let mock = openidea_plugin::mock::MockHost::install()
            .with_capabilities(&["project.read", "events"]);
        let mut app = ChinesePhpDocument::default();
        let doc = Document {
            path: "/project/a.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\n$x = empty($y);\n".into(),
        };
        let at = Position::new(1, 5); // `empty` 词中
        let hover = app.hover(&doc, at).expect("empty 应出卡");
        assert!(hover.markdown.contains("检查变量是否为空") || hover.markdown.contains("说明"), "{}", hover.markdown);
        assert!(!hover.markdown.contains("no source declaration"), "不得是构造占位文案");
        drop(mock);
    }

    #[test]
    fn cross_file_hover_hits_prerendered_card() {
        // UX 契约：索引期预渲染后，跨文件 hover 首见即完整（零远程、零降级）。
        use openidea_plugin::indexing::DocumentIndexer;
        let mock = openidea_plugin::mock::MockHost::install()
            .with_capabilities(&["project.read", "events"]);
        let mut app = ChinesePhpDocument::default();
        let def_text = "<?php\n/** 发验证码。 */\nfunction legacySend() {}\n";
        let idx = openidea_plugin::indexing::Document {
            path: "/project/src/Legacy.php".into(),
            text: def_text.into(),
            symbols: vec![openidea_plugin::indexing::Symbol {
                name: "legacySend".into(),
                kind: "function".into(),
                container: None,
                range: openidea_plugin::Range::new(Position::new(2, 0), Position::new(2, 10)),
            }],
        };
        app.mark_hot("/project/src/Legacy.php"); // 冷热分流：打开中的文件才建索引
        app.index(&idx);
        let doc = Document {
            path: "/project/use.php".into(),
            language: "php".into(),
            version: 1,
            text: "<?php\nlegacySend();\n".into(),
        };
        let word = call::Call { name: "legacySend".into(), start: 6, end: 16 };
        let card = app.source_card(&doc, &word, "php").expect("跨文件 hover 首见应完整");
        assert!(card.contains("发验证码"), "{card}");
        assert!(card.contains("Legacy.php"), "{card}");
        drop(mock);
    }

    #[test]
    fn hover_returns_name_range_and_attribution() {
        let _mock = MockHost::install();
        let mut plugin = ChinesePhpDocument::default();
        let doc = document("php", "<?php STRLEN('x');");
        let hover = plugin.hover(&doc, Position { line: 0, character: 8 }).unwrap();
        assert!(hover.markdown.contains("CC BY 3.0"));
        assert!(hover.markdown.contains("PHP 手册中文译本"));
        assert_eq!(hover.range, Some(Range {
            start: Position { line: 0, character: 6 },
            end: Position { line: 0, character: 12 },
        }));
    }

    #[test]
    fn multibyte_identifiers_and_fullwidth_punctuation_stay_safe() {
        // 对抗边界（0.6.0 测试补强）：中文函数名悬停不 panic、全角标点不卡死不出卡。
        let _mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        let mut app = ChinesePhpDocument::default();
        // 中文函数名：不 panic（可出卡可不出，但绝不崩）
        let text = "<?php\nfunction 计算价格($x) {}\n计算价格(1);\n";
        let doc = Document {
            path: "/project/cn.php".into(),
            language: "php".into(),
            version: 1,
            text: text.into(),
        };
        let line2 = "计算价格(1);";
        let col = line2.find("计算价格").unwrap() as u32 + 1;
        let _ = app.hover(&doc, Position::new(2, col));
        // 全角标点密集：不 panic、不误出卡
        let weird = "<?php\n$x = （strlen）　；\n";
        let doc = Document {
            path: "/project/weird.php".into(),
            language: "php".into(),
            version: 1,
            text: weird.into(),
        };
        let hover = app.hover(&doc, Position::new(1, 6));
        assert!(hover.is_none(), "全角括号内的 strlen 不应误出卡：{:?}", hover.map(|h| h.markdown));
    }

    #[test]
    fn hover_ignores_other_languages_unknown_functions_and_strings() {
        let _mock = MockHost::install();
        let mut plugin = ChinesePhpDocument::default();
        let at = Position { line: 0, character: 8 };
        assert!(plugin.hover(&document("javascript", "<?php strlen('x');"), at).is_none());
        assert!(plugin.hover(&document("php", "<?php unknown_987();"), at).is_none());
        assert!(plugin.hover(&document("php", "<?php 'strlen(x)';"), at).is_none());
    }

    #[test]
    fn blade_template_php_block_gets_hover_and_html_area_is_quiet() {
        // Blade 契约（0.6.0）：*.blade.php 的 PHP 块内悬停出卡，HTML 区不打扰。
        let mock = openidea_plugin::mock::MockHost::install()
            .with_capabilities(&["project.read", "events"]);
        let mut app = ChinesePhpDocument::default();
        let text = "<div>\n<?php echo strlen($x); ?>\n</div>\n";
        let doc = Document {
            path: "/project/resources/views/a.blade.php".into(),
            language: "blade".into(),
            version: 1,
            text: text.into(),
        };
        let line1 = "<?php echo strlen($x); ?>";
        let col = line1.find("strlen").unwrap() as u32 + 2;
        let at = Position::new(1, col);
        // 块内 strlen 悬停出卡，范围换算回原文档第 1 行
        let hover = app.hover(&doc, at).expect("blade 块内 strlen 应出卡");
        assert!(hover.markdown.contains("字符串长度") || hover.markdown.contains("strlen"), "{}", hover.markdown);
        assert_eq!(hover.range.map(|r| r.start.line), Some(1), "范围应落在原文档第 1 行");
        // 光标在 HTML 区 → 不出卡
        assert!(app.hover(&doc, Position::new(0, 2)).is_none(), "HTML 区不打扰");
        drop(mock);
    }

    #[test]
    fn blade_with_multibyte_html_does_not_panic() {
        // 回归（整体检查抓出）：中文 HTML 区的逐字节扫描不得 panic——
        // php_block_at 曾因 text[i..] 非边界切片在真实 blade 模板上崩溃。
        let mock = openidea_plugin::mock::MockHost::install()
            .with_capabilities(&["project.read", "events"]);
        let mut app = ChinesePhpDocument::default();
        let text = "<div class=\"标题\">中文说明：订单列表</div>\n<?php echo strlen($x); ?>\n<p>结尾</p>\n";
        let doc = Document {
            path: "/project/resources/views/order.blade.php".into(),
            language: "blade".into(),
            version: 1,
            text: text.into(),
        };
        // 中文 HTML 区悬停：不 panic、不出卡
        let hover = app.hover(&doc, Position::new(0, 16));
        assert!(hover.is_none(), "中文 HTML 区不打扰");
        // 中文包围的 PHP 块内悬停：照常出卡
        let line1 = "<?php echo strlen($x); ?>";
        let col = line1.find("strlen").unwrap() as u32 + 2;
        let hover = app.hover(&doc, Position::new(1, col)).expect("中文包围的 PHP 块内应出卡");
        assert!(hover.markdown.contains("strlen") || hover.markdown.contains("字符串长度"), "{}", hover.markdown);
        drop(mock);
    }

    #[test]
    fn parent_call_resolves_via_parent_class_chain() {
        // parent:: 契约（0.6.0）：parent::method( 悬停按所在类的父类链解析定义。
        // 源码卡片在「隐藏系统悬浮」开关开启时进入 hover 主路径（README 契约）。
        use openidea_plugin::indexing::DocumentIndexer;
        let mock = openidea_plugin::mock::MockHost::install()
            .with_capabilities(&["project.read", "events"]);
        mock.set_setting(crate::app::SETTING_HIDE_LSP, "true");
        mock.add_file("composer.json", "{}");
        mock.add_file(
            "src/Base.php",
            "<?php\nnamespace App;\nclass Base {\n    /** 保存基类方法。 */\n    public function save() {}\n}\n",
        );
        let mut app = ChinesePhpDocument::default();
        app.mark_hot("/project/src/Base.php");
        app.index(&openidea_plugin::indexing::Document {
            path: "/project/src/Base.php".into(),
            text: "<?php\nnamespace App;\nclass Base {\n    /** 保存基类方法。 */\n    public function save() {}\n}\n".into(),
            symbols: vec![openidea_plugin::indexing::Symbol {
                name: "save".into(),
                kind: "method".into(),
                container: Some("Base".into()),
                range: openidea_plugin::Range::new(Position::new(4, 4), Position::new(4, 8)),
            }],
        });
        let text = "<?php\nnamespace App;\nclass Svc extends Base {\n    public function run() {\n        parent::save();\n    }\n}\n";
        let doc = Document {
            path: "/project/src/Svc.php".into(),
            language: "php".into(),
            version: 1,
            text: text.into(),
        };
        let line4 = "        parent::save();";
        let col = line4.find("save").unwrap() as u32 + 1;
        let hover = app.hover(&doc, Position::new(4, col));
        assert!(hover.is_some(), "parent::save() 应经父类链出卡");
        let md = hover.unwrap().markdown;
        assert!(md.contains("保存基类方法") || md.contains("save"), "{}", md);
        drop(mock);
    }

    #[test]
    fn enum_builtin_methods_and_case_hover() {
        // 枚举契约（0.6.0）：enum 类的 cases/from/tryFrom 出卡，枚举 case 悬停有声明卡。
        // 源码卡片在「隐藏系统悬浮」开关开启时进入 hover 主路径（README 契约）。
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        mock.set_setting(crate::app::SETTING_HIDE_LSP, "true");
        let mut app = ChinesePhpDocument::default();
        let text = "<?php\n/** 订单状态。 */\nenum Status: string {\n    case Paid = 'paid';\n}\n$x = Status::from('paid');\n$all = Status::cases();\n";
        let doc = Document {
            path: "/project/src/Status.php".into(),
            language: "php".into(),
            version: 1,
            text: text.into(),
        };
        // Status::from( → BackedEnum::from 内置卡
        let line5 = "$x = Status::from('paid');";
        let col = line5.find("from").unwrap() as u32 + 1;
        let hover = app.hover(&doc, Position::new(5, col)).expect("Status::from 应出卡");
        assert!(hover.markdown.contains("备份值"), "{}", hover.markdown);
        // Status::cases() → UnitEnum::cases 内置卡
        let line6 = "$all = Status::cases();";
        let col = line6.find("cases").unwrap() as u32 + 1;
        let hover = app.hover(&doc, Position::new(6, col)).expect("Status::cases 应出卡");
        assert!(hover.markdown.contains("全部 case"), "{}", hover.markdown);
        // 枚举 case 声明悬停：出声明卡
        let line3 = "    case Paid = 'paid';";
        let col = line3.find("Paid").unwrap() as u32 + 1;
        let hover = app.hover(&doc, Position::new(3, col));
        assert!(hover.is_some(), "枚举 case 应出声明卡");
    }
}
