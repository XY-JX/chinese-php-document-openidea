#![allow(clippy::indexing_slicing)] // 手写字节游标/行索引：越界由扫描器与有界循环排除（豁免政策见 lib.rs）
//! 导航边提取（`DocumentIndexer`）：从源码提取定义/引用键与继承别名，
//! 供宿主项目图回答跳转定义/装订线/找引用；本模块纯函数、可单测。
//!
//! 键空间约定（宿主按**精确键**匹配，别名提供层级解析）：
//! - 类：`App\Service\LimitService`（全限定名）
//! - 方法：`App\Service\LimitService#isBanned`（`#` 分隔；继承/trait 经别名 `Child#` → `Parent#`）
//! - 函数：`App\foo`；未限定调用同时出全局 `foo` 锚点（覆盖全局回退语义）
//!
//! 定义键按「文件命名空间 + 短名」展开（本地声明，不查导入表）；
//! 引用键查导入表/命名空间（调用点写的是解析后的目标）。
//!
//! 引用覆盖高信号集（导入/继承/注解/new/静态/可解析的方法与函数调用）；
//! 类型提示（参数/返回/属性）不在图内——由 LSP 全量结果合并补齐，图只负责
//! 「即时首屏」（l0ng-ai/openidea#11002）。

use openidea_plugin::Range;
use openidea_plugin::indexing::Symbol;

use super::call::{callee_name, is_global_call};
use super::php_scan::{self, PhpScan};
use super::receiver;

/// 单文件的定义/引用边。
pub struct EdgeMap {
    pub definitions: Vec<(String, Range)>,
    pub references: Vec<(String, Range)>,
    /// `(前缀, 目标)`：`Child#` → `Parent#`（两者都以 `#` 结尾，宿主校验）。
    pub aliases: Vec<(String, String)>,
}

/// 声明键：本地声明就是「文件命名空间 + 短名」，不查导入表（导入不能改写本文件的类身份）。
fn local_key(name: &str, scan: &PhpScan) -> String {
    let name = name.trim_start_matches('\\');
    if name.contains('\\') {
        return name.to_string();
    }
    match scan.namespace.as_deref() {
        Some(ns) if !ns.is_empty() => format!("{ns}\\{name}"),
        _ => name.to_string(),
    }
}

/// 引用键：名字 → 全限定键：含 `\` 的原样（去前导 `\`）；短名经导入表/命名空间解析。
/// hover 按它反查索引期预渲染的定义卡（与定义键同空间）。
pub(crate) fn class_key(name: &str, scan: &PhpScan) -> String {
    if name.contains('\\') {
        name.trim_start_matches('\\').to_string()
    } else {
        php_scan::resolve(name, scan).unwrap_or_else(|| name.to_string())
    }
}

/// 提取 `text` 的导航边。`symbols` 是宿主语法引擎抽出的符号（定义锚点）。
pub fn edges_for(text: &str, symbols: &[Symbol]) -> EdgeMap {
    let scan = php_scan::scan(text);
    let mut definitions = Vec::new();
    let mut references = Vec::new();
    let mut aliases = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let ix = crate::support::text::LineIndex::new(text);
    let name_range = |start: usize, end: usize| ix.range(text, start, end);
    let mut push_ref = |key: String, range: Range, references: &mut Vec<(String, Range)>| {
        if seen.insert((key.clone(), range.start.line, range.start.character)) {
            references.push((key, range));
        }
    };

    // 1) 定义：宿主已抽出符号（名称/种类/容器/范围），映射到键空间即可。
    //    kind 是 camelCase 字符串（"enumMember"/"constructor" 要精确判别，不能子串包含）。
    for s in symbols {
        let kind = s.kind.to_ascii_lowercase();
        let key = match kind.as_str() {
            "class" | "interface" | "trait" | "enum" | "struct" => Some(local_key(&s.name, &scan)),
            "method" | "constructor" => {
                s.container.as_deref().map(|c| format!("{}#{}", local_key(c, &scan), s.name))
            }
            // 函数定义的容器是命名空间（块状 namespace）或外层函数——FQN 只看文件命名空间。
            "function" => Some(local_key(&s.name, &scan)),
            _ => None,
        };
        if let Some(key) = key.filter(|k| !k.is_empty()) {
            definitions.push((key, s.range));
        }
    }

    // 2) 继承/trait 别名：`class Child extends Parent` / `use T;` → `Child#…` 也解析到 `Parent#…`。
    let mut alias_seen = std::collections::HashSet::new();
    for class in &scan.classes {
        let child = local_key(&class.name, &scan);
        if child.is_empty() {
            continue;
        }
        for parent in &class.parents {
            let target = class_key(parent, &scan);
            if target.is_empty() || target == child {
                continue;
            }
            let pair = (format!("{child}#"), format!("{target}#"));
            if alias_seen.insert(pair.clone()) {
                aliases.push(pair);
            }
        }
    }

    // 3) use 导入：每条导入都是一次类/函数/常量引用（函数导入无锚点，跳过）。
    for im in scan.imports.iter().chain(scan.fn_imports.iter()) {
        if im.at < im.end && im.end <= text.len() {
            let key = im.fqn.trim_start_matches('\\').to_string();
            push_ref(key, name_range(im.at, im.end), &mut references);
        }
    }

    // 4) 注解引用：docblock 的 @Name（DocTag 带锚点）与 `#[Attr]` 属性行。
    for tag in php_scan::all_doc_tags(&scan, text) {
        let key = class_key(&tag.name, &scan);
        push_ref(key, name_range(tag.start, tag.end), &mut references);
    }
    for (start, end) in attribute_ranges(text) {
        let raw = &text[start..end];
        let key = class_key(raw, &scan);
        // 锚点从名字起算（跳过前导 `\`），与调用路径同位去重。
        let name_at = start + (raw.len() - raw.trim_start_matches('\\').len());
        push_ref(key, name_range(name_at, end), &mut references);
    }

    // 5) 调用点：`new X`（类引用）/ 可解析成员调用（方法键）/ 裸调用（函数键 + 全局回退）。
    crate::support::text::for_each_call_paren(text, |paren| {
        let Some((name_start, callee)) = callee_name(text, paren) else { return true };
        if crate::app::PHP_KEYWORDS.contains(&callee.to_ascii_lowercase().as_str()) {
            return true;
        }
        let range = name_range(name_start, name_start + callee.len());
        // 前导 `\` 已从 callee 剥掉：名字位置前一字符是 `\` 即全限定全局。
        let fqn_global = name_start > 0 && text.as_bytes()[name_start - 1] == b'\\';
        let key_of = |name: &str| -> String {
            if fqn_global {
                name.to_string()
            } else {
                class_key(name, &scan)
            }
        };
        if is_new_target(text, name_start) {
            push_ref(key_of(callee), range, &mut references);
            return true;
        }
        // `parent::m(`：按所在类出键，经别名解析到父类/trait 的定义。
        if text[..name_start].trim_end().ends_with("parent::") {
            if let Some(class) = receiver::resolve_class(text, name_start, &receiver::Receiver::This) {
                let key = class_key(&class, &scan);
                if !key.is_empty() {
                    push_ref(format!("{key}#{callee}"), range, &mut references);
                }
            }
            return true;
        }
        match receiver::receiver_before(text, name_start) {
            // $o->m( / X::m( / $this->m(：方法键（接收者可解析才出，宁缺勿错）
            Some(recv) => {
                // Class 接收者保留限定名（resolve_class 截成短名，导航键要完整段）。
                let class = match &recv {
                    receiver::Receiver::Class(n) => Some(n.clone()),
                    _ => receiver::resolve_class(text, name_start, &recv),
                };
                if let Some(class) = class {
                    let key = class_key(&class, &scan);
                    if !key.is_empty() {
                        push_ref(format!("{key}#{callee}"), range, &mut references);
                    }
                }
            }
            // 裸调用：命名空间内函数 + 全局回退两个键（PHP 的全局回退语义）。
            // 内置函数不进图：项目图里永远没有它们的定义（手册才是定义），
            // 留着只占宿主 20 万关联总帽；跳内置由 LSP 瞬时完成，导航零损失。
            None => {
                if !is_global_call(text, name_start) {
                    return true;
                }
                if crate::content::docs::is_builtin(callee) {
                    return true;
                }
                push_ref(key_of(callee), range, &mut references);
                if !fqn_global && scan.namespace.is_some() && !callee.contains('\\') {
                    push_ref(callee.to_string(), range, &mut references);
                }
            }
        }
        true
    });

    EdgeMap { definitions, references, aliases }
}

/// `new X(` 的 `X`（构造调用按类引用，不当函数）；`renew X(` 等同名前缀不算。
/// `new` 与类名之间允许空白 / `\` / 注释（`new /*c*/ \Foo(`）。
fn is_new_target(text: &str, name_start: usize) -> bool {
    // 向前只吃间隔（空白 / \ / 注释）再看紧邻词——O(间隔)。
    // 曾用 rfind("new") 全前缀回扫：含大量 "new" 子串的文件 O(n²)，
    // 烧穿 CPU fuel（0.5.21 崩溃根因）。
    let b = text.as_bytes();
    let mut i = name_start;
    loop {
        while i > 0 && (b[i - 1].is_ascii_whitespace() || b[i - 1] == b'\\') {
            i -= 1;
        }
        // 块注释尾 */：回溯到配对 /* 再继续。
        if i >= 2 && b[i - 2] == b'*' && b[i - 1] == b'/' {
            let mut j = i - 2;
            while j >= 2 && !(b[j - 2] == b'/' && b[j - 1] == b'*') {
                j -= 1;
            }
            i = j.saturating_sub(2);
            continue;
        }
        // 行注释 # 或 //：回到行首继续。
        if i > 0 && (b[i - 1] == b'#' || (i >= 2 && b[i - 2] == b'/' && b[i - 1] == b'/')) {
            i = text[..i].rfind('\n').map_or(0, |pos| pos + 1);
            continue;
        }
        break;
    }
    let mut start = i;
    while start > 0 && (b[start - 1].is_ascii_alphanumeric() || b[start - 1] == b'_') {
        start -= 1;
    }
    text.get(start..i) == Some("new")
}


/// `#[Attr]` / `#[\Attr(…)]` 属性段里的名字字节区间（含 `#` 组里的多个属性）。
fn attribute_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let b = text.as_bytes();
    let mut i = 0usize;
    while i + 1 < b.len() {
        if b[i] == b'#' && b[i + 1] == b'[' {
            let mut j = i + 2;
            loop {
                while j < b.len() && (b[j] == b' ' || b[j] == b'\t' || b[j] == b',') {
                    j += 1;
                }
                let start = j;
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] == b'\\' || b[j] >= 128) {
                    j += 1;
                }
                if j == start {
                    break;
                }
                out.push((start, j));
                // 跳过实参 `(...)`，逗号后同段还有下一个属性
                while j < b.len() && b[j] != b',' && b[j] != b']' {
                    if b[j] == b'(' {
                        let mut depth = 1;
                        j += 1;
                        while j < b.len() && depth > 0 {
                            depth += i32::from(b[j] == b'(') - i32::from(b[j] == b')');
                            j += 1;
                        }
                    } else {
                        j += 1;
                    }
                }
                if j >= b.len() || b[j] == b']' {
                    break;
                }
            }
            i = j;
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::{Position, Range as Rng};

    fn range(line: u32, character: u32) -> Rng {
        Rng { start: Position::new(line, character), end: Position::new(line, character + 1) }
    }

    fn sym(name: &str, kind: &str, container: Option<&str>) -> Symbol {
        Symbol {
            name: name.to_string(),
            kind: kind.to_string(),
            container: container.map(str::to_string),
            range: range(0, 0),
        }
    }

    fn defs(edges: &EdgeMap) -> Vec<&str> {
        edges.definitions.iter().map(|(k, _)| k.as_str()).collect()
    }

    fn refs(edges: &EdgeMap) -> Vec<&str> {
        edges.references.iter().map(|(k, _)| k.as_str()).collect()
    }

    fn alias_pairs(edges: &EdgeMap) -> Vec<(&str, &str)> {
        edges.aliases.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect()
    }

    #[test]
    fn defs_map_symbol_kinds_exactly() {
        // enumMember / property / namespace 不能被子串匹配误当类或方法。
        let symbols = vec![
            sym("LimitService", "class", Some("App\\Service")),
            sym("Cache", "interface", Some("App\\Service")),
            sym("Flushable", "trait", None),
            sym("Status", "enum", None),
            sym("isBanned", "method", Some("LimitService")),
            sym("__construct", "constructor", Some("LimitService")),
            sym("helper", "function", None),
            sym("Open", "enumMember", Some("Status")),
            sym("$cache", "property", Some("LimitService")),
            sym("App\\Service", "namespace", None),
        ];
        let edges = edges_for("<?php\nnamespace App\\Service;\n", &symbols);
        let got = defs(&edges);
        assert!(got.contains(&"App\\Service\\LimitService"), "{got:?}");
        assert!(got.contains(&"App\\Service\\Cache"), "{got:?}");
        assert!(got.contains(&"App\\Service\\Flushable"), "{got:?}");
        assert!(got.contains(&"App\\Service\\Status"), "{got:?}");
        assert!(got.contains(&"App\\Service\\LimitService#isBanned"), "{got:?}");
        assert!(got.contains(&"App\\Service\\LimitService#__construct"), "{got:?}");
        assert!(got.contains(&"App\\Service\\helper"), "{got:?}");
        // 类容器是命名空间、方法容器是类短名——都走 local_key。
        assert_eq!(got.len(), 7, "{got:?}");
    }

    #[test]
    fn function_defs_ignore_container() {
        // 块状 namespace 里函数的 container 是命名空间，不是类——FQN 仍按文件命名空间展开。
        let symbols = vec![
            sym("App\\Console", "namespace", None),
            sym("helper", "function", Some("App\\Console")),
            sym("inner", "function", Some("helper")),
        ];
        let edges = edges_for("<?php\nnamespace App\\Console;\n", &symbols);
        let got = defs(&edges);
        assert!(got.contains(&"App\\Console\\helper"), "{got:?}");
        assert!(got.contains(&"App\\Console\\inner"), "{got:?}");
    }

    #[test]
    fn extends_implements_trait_use_all_alias() {
        let text = "<?php\nnamespace App;\n\
            class Child extends Parent1 {}\n\
            interface Iface extends Base1, Base2 {}\n\
            class Impl implements Iface {}\n\
            enum E: string implements Iface {}\n\
            class WithTrait { use T1, T2; }\n";
        let edges = edges_for(text, &[]);
        let pairs = alias_pairs(&edges);
        assert!(pairs.contains(&("App\\Child#", "App\\Parent1#")), "{pairs:?}");
        assert!(pairs.contains(&("App\\Iface#", "App\\Base1#")), "{pairs:?}");
        assert!(pairs.contains(&("App\\Iface#", "App\\Base2#")), "{pairs:?}");
        assert!(pairs.contains(&("App\\Impl#", "App\\Iface#")), "{pairs:?}");
        assert!(pairs.contains(&("App\\E#", "App\\Iface#")), "{pairs:?}");
        assert!(pairs.contains(&("App\\WithTrait#", "App\\T1#")), "{pairs:?}");
        assert!(pairs.contains(&("App\\WithTrait#", "App\\T2#")), "{pairs:?}");
    }

    #[test]
    fn extends_resolves_import_alias_and_fqn() {
        let text = "<?php\nnamespace App;\nuse Vendor\\Base as B;\n\
            class A extends B {}\n\
            class C extends \\Core\\D {}\n\
            class E extends \\Core\\D {}\n";
        let edges = edges_for(text, &[]);
        let pairs = alias_pairs(&edges);
        assert!(pairs.contains(&("App\\A#", "Vendor\\Base#")), "{pairs:?}");
        assert!(pairs.contains(&("App\\C#", "Core\\D#")), "{pairs:?}");
        // 不同子类各自成条（目标同名不去重）。
        assert_eq!(pairs.len(), 3, "{pairs:?}");
    }

    #[test]
    fn import_anchors_and_function_import_without_anchor() {
        let text = "<?php\nnamespace App;\nuse Service\\Limit as Lim;\nuse function Str\\len;\nuse Other\\{A, B as C};\n";
        let edges = edges_for(text, &[]);
        let refs = edges.references.clone();
        let key_at = |ch: u32| -> Vec<&str> {
            refs.iter().filter(|(_, r)| r.start.character == ch).map(|(k, _)| k.as_str()).collect()
        };
        // use Service\Limit as Lim; → 名字锚点在 Limit（列 4 起）。
        assert_eq!(key_at(4), vec!["Service\\Limit"], "{:?}", refs);
        // use function Str\len; 无锚点。
        assert!(refs.iter().all(|(_, r)| r.start.line != 3), "{:?}", refs);
        // 组 use：A（列 11）、B（列 14）各一个锚点。
        assert_eq!(key_at(11), vec!["Other\\A"], "{:?}", refs);
        assert_eq!(key_at(14), vec!["Other\\B"], "{:?}", refs);
        assert_eq!(refs.iter().filter(|(k, _)| k.starts_with("Other\\")).count(), 2, "{:?}", refs);
    }

    #[test]
    fn import_anchor_utf16_positions() {
        // 列按 UTF-16 计：BMP 汉字 1 单位、增补平面字符 2 单位（代理对）。
        let text = "<?php\n// \u{1F600}\nuse App\\\u{20001} as M;\n";
        let edges = edges_for(text, &[]);
        assert_eq!(edges.references.len(), 1, "{:?}", edges.references);
        let (key, r) = &edges.references[0];
        assert_eq!(key, "App\\\u{20001}");
        assert_eq!(r.start.line, 2);
        assert_eq!(r.start.character, 4); // "use " 之后
        // App\ = 4 单位 + 𠀁 = 2 单位（代理对）。
        assert_eq!(r.end.character, 4 + 6, "{r:?}");
    }

    #[test]
    fn annotations_and_attributes() {
        let text = "<?php\nnamespace App;\n\
            /** @Route(\"/x\") */\n\
            #[\\Attr1(1), Attr2]\n\
            class C {}\n";
        let edges = edges_for(text, &[]);
        let keys = refs(&edges);
        assert!(keys.contains(&"App\\Route"), "{keys:?}");
        assert!(keys.contains(&"Attr1"), "{keys:?}"); // 前导 \ = 全局
        assert!(keys.contains(&"App\\Attr2"), "{keys:?}");
    }

    #[test]
    fn attribute_with_call_dedups() {
        let text = "<?php\n#[Route(\"/x\")]\nclass C {}\n";
        let edges = edges_for(text, &[]);
        let routes = edges.references.iter().filter(|(k, _)| *k == "Route").count();
        assert_eq!(routes, 1, "{:?}", edges.references);
    }

    #[test]
    fn standard_doc_tags_are_not_references() {
        let text = "<?php\n/** @param Foo $x @return Bar @deprecated */\nclass C {}\n";
        let edges = edges_for(text, &[]);
        assert!(refs(&edges).is_empty(), "{:?}", edges.references);
    }

    #[test]
    fn new_targets_variants() {
        let text = "<?php\nnamespace App;\nuse Service\\LimitService;\n\
            $a = new LimitService(1);\n\
            $b = new \\Core\\Thing();\n\
            $c = new \\Thing();\n\
            $d = new class(1) {};\n\
            $e = renew(LimitService);\n\
            $f = new /*c*/ \\Core\\Thing();\n\
            $g = new 中文类();\n";
        let edges = edges_for(text, &[]);
        let keys = refs(&edges);
        assert!(keys.contains(&"Service\\LimitService"), "{keys:?}");
        assert!(keys.contains(&"Core\\Thing"), "{keys:?}");
        assert!(keys.contains(&"Thing"), "{keys:?}"); // 全局类
        assert!(keys.contains(&"App\\中文类"), "{keys:?}");
        // new class( 不是类引用；renew( 不是 new。
        assert!(!keys.contains(&"class"), "{keys:?}");
        let renew_calls = edges.references.iter().filter(|(k, _)| k == "App\\renew" || k == "renew").count();
        assert_eq!(renew_calls, 2, "{keys:?}"); // renew( 本身是函数调用（命名空间 + 全局回退）
    }

    #[test]
    fn receiver_calls() {
        let text = "<?php\nnamespace App;\nuse Service\\LimitService;\n\
            class C extends Base {\n\
                public function m() {\n\
                    $this->m();\n\
                    self::m();\n\
                    parent::m();\n\
                    static::m();\n\
                    LimitService::isBanned();\n\
                    \\Core\\X::go();\n\
                    $o = new LimitService();\n\
                    $o->isBanned();\n\
                    $o?->isBanned();\n\
                    $this->cache->flush();\n\
                    $u->unknown();\n\
                }\n\
            }\n";
        let edges = edges_for(text, &[]);
        let keys = refs(&edges);
        // $this/self/static：所在类。
        assert!(keys.contains(&"App\\C#m"), "{keys:?}");
        // parent::：也按所在类出键，经别名到父类。
        assert!(keys.iter().filter(|k| **k == "App\\C#m").count() >= 3, "{keys:?}");
        // 静态调用：导入别名解析。
        assert!(keys.contains(&"Service\\LimitService#isBanned"), "{keys:?}");
        assert!(keys.contains(&"Core\\X#go"), "{keys:?}");
        // $o = new LimitService() 后 $o->isBanned()：new 赋值可解析。
        assert!(keys.contains(&"Service\\LimitService#isBanned"), "{keys:?}");
        // 属性链 $this->cache->flush()：cache 无类型 → 不出键（宁缺）。
        assert!(!keys.contains(&"App\\C#flush"), "{keys:?}");
        // 不可解析接收者：不出键。
        assert!(!keys.contains(&"App\\u#unknown"), "{keys:?}");
    }

    #[test]
    fn bare_calls_namespace_and_global_fallback() {
        let text = "<?php\nnamespace App;\nhelper(1);\n\\fqn_only(2);\nFoo\\other(3);\nhelper (4);\n助手(5);\n";
        let edges = edges_for(text, &[]);
        let keys = refs(&edges);
        // 未限定：命名空间键 + 全局回退键。
        assert!(keys.contains(&"App\\helper"), "{keys:?}");
        assert!(keys.contains(&"helper"), "{keys:?}");
        // 全限定全局：只有全局键。
        assert!(keys.contains(&"fqn_only"), "{keys:?}");
        assert!(!keys.contains(&"App\\fqn_only"), "{keys:?}");
        // 限定函数：原样键。
        assert!(keys.contains(&"Foo\\other"), "{keys:?}");
        assert!(!keys.contains(&"App\\Foo\\other"), "{keys:?}");
        assert!(!keys.contains(&"other"), "{keys:?}");
        // 括号前空白、多字节名。
        assert!(keys.iter().filter(|k| **k == "App\\helper").count() >= 2, "{keys:?}");
        assert!(keys.contains(&"App\\助手"), "{keys:?}");
    }

    #[test]
    fn fqn_global_call_only_global_key() {
        let text = "<?php\nnamespace App;\n\\helper(2);\n";
        let edges = edges_for(text, &[]);
        let keys = refs(&edges);
        assert_eq!(keys, vec!["helper"], "{keys:?}");
    }

    #[test]
    fn calls_not_refs() {
        // 声明、关键字、变量可调用、字符串注释里的括号都不是引用。
        let text = "<?php\nnamespace App;\n\
            function decl($x) { }\n\
            $cb = 'x'; $cb(1);\n\
            if (true) { while (false) {} }\n\
            foreach ([] as $v) {}\n\
            // comment call(1)\n\
            $s = 'str(1)';\n";
        let edges = edges_for(text, &[]);
        let keys = refs(&edges);
        assert!(!keys.contains(&"App\\decl"), "{keys:?}");
        assert!(!keys.contains(&"App\\if") && !keys.contains(&"App\\while"), "{keys:?}");
        assert!(!keys.iter().any(|k| k.contains("comment") || k.contains("str")), "{keys:?}");
    }

    #[test]
    fn declaration_with_space_before_paren_not_ref() {
        let text = "<?php\nfunction foo (x) { }\n";
        let edges = edges_for(text, &[]);
        assert!(refs(&edges).is_empty(), "{:?}", edges.references);
    }

    #[test]
    fn call_with_space_before_paren_is_ref() {
        let text = "<?php\nfoo (1);\n";
        let edges = edges_for(text, &[]);
        assert!(refs(&edges).contains(&"foo"), "{:?}", edges.references);
    }

    #[test]
    fn quadratic_bombs_stay_fast() {
        // 每调用点全前缀回扫是 O(n²)：0.5.20 上 release 实测 newbomb 404ms / varbomb 793ms
        // （45KB 就 793ms，真实文件必然烧穿 CPU fuel 被杀）；有界后各 ~3ms。
        let mut newbomb = String::from("<?php\n");
        for i in 0..3000 {
            newbomb.push_str(&format!("$renew_{i} = newest_{i} + known_{i}; fn_{i}(1);\n"));
        }
        let mut varbomb = String::from("<?php\n");
        for i in 0..2000 {
            varbomb.push_str(&format!("$data = {i};\n"));
        }
        for _ in 0..500 {
            varbomb.push_str("$data->m1($data); $data->m2();\n");
        }
        let started = std::time::Instant::now();
        let a = edges_for(&newbomb, &[]);
        let b = edges_for(&varbomb, &[]);
        assert_eq!(a.references.len(), 3000, "newbomb 每个调用一个引用");
        let _ = b;
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "对抗输入不得退化为 O(n²)：{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn myfunction_call_is_not_declaration() {
        let text = "<?php\nmyfunction foo(1);\n";
        let edges = edges_for(text, &[]);
        assert!(refs(&edges).contains(&"foo"), "{:?}", edges.references);
    }
}


#[cfg(test)]
mod bench {
    //! 热路径基准（`cargo test --release bench_hot -- --ignored --nocapture`）：
    //! 输入 D:\phpEnv\www\work\bench\*.php（真实项目大文件），测本地纯计算成本。
    use super::*;
    use std::time::Instant;

    fn load(name: &str) -> Option<String> {
        std::fs::read_to_string(format!(r"D:\phpEnv\www\work\bench\{name}")).ok()
    }

    #[test]
    #[ignore]
    fn bench_hot_path() {
        for name in ["bench-normal.php", "bench-geojson.php", "bench-fnsigmap.php", "bench-newbomb.php", "bench-varbomb.php"] {
            let Some(text) = load(name) else {
                println!("{name}: 输入缺失，跳过");
                continue;
            };
            let n = text.len();
            let t = Instant::now();
            let scan = crate::parse::php_scan::scan(&text);
            let scan_ms = t.elapsed().as_secs_f64() * 1000.0;

            let t = Instant::now();
            let tokens = crate::parse::call::tokenize(&text);
            let tok_ms = t.elapsed().as_secs_f64() * 1000.0;
            let tok_n = tokens.len();

            let t = Instant::now();
            let edges = edges_for(&text, &[]);
            let edges_ms = t.elapsed().as_secs_f64() * 1000.0;

            let t = Instant::now();
            let mut calls = 0u64;
            crate::support::text::for_each_call_paren(&text, |paren| {
                let _ = callee_name(&text, paren);
                let _ = is_global_call(&text, paren);
                calls += 1;
                true
            });
            let walk_ms = t.elapsed().as_secs_f64() * 1000.0;

            // 模拟诊断逐调用点换算 Range（LineIndex vs SDK position）
            let t = Instant::now();
            let ix = crate::support::text::LineIndex::new(&text);
            let mut acc = 0u32;
            crate::support::text::for_each_call_paren(&text, |paren| {
                if let Some((start, name)) = callee_name(&text, paren) {
                    let r = ix.range(&text, start, start + name.len());
                    acc = acc.wrapping_add(r.start.line);
                }
                true
            });
            let ix_ms = t.elapsed().as_secs_f64() * 1000.0;

            println!(
                "{name}: {n} bytes, scan {:.1}ms, tokenize {:.1}ms ({tok_n} tokens), edges_for {:.1}ms (defs {} refs {} aliases {}), call-walk {:.1}ms ({calls} parens), range-convert {:.1}ms",
                scan_ms, tok_ms, edges_ms, edges.definitions.len(), edges.references.len(), edges.aliases.len(), walk_ms, ix_ms
            );
            let _ = scan;
            let _ = acc;
        }
    }
}
