#![allow(clippy::indexing_slicing)] // 压缩块表头是手写字节游标（有界，同解析器豁免政策）
//! 内置文档表封装：生成表的查询接口与卡片内容选择。
//!
//! 表由 Node 构建器从 php/doc-zh / php/doc-en 生成（`data/*.rs`），编译期嵌入。

// 压缩数据块（48KB 原文块 raw-deflate；0.5.27：9MB 表 → 1.3MB，wasm 与内存同步瘦身）。
static FUNCTIONS_Z: &[u8] = include_bytes!("../../data/functions.z");
static FUNCTIONS_EN_Z: &[u8] = include_bytes!("../../data/functions_en.z");
static CONSTANTS_Z: &[u8] = include_bytes!("../../data/constants.z");
static CONSTANTS_EN_Z: &[u8] = include_bytes!("../../data/constants_en.z");

/// 条目取值：块只解压一次（泄漏为 'static 供切片；活跃块有限）。
fn z_entry(blob: &'static [u8], block: u32, start: u32, end: u32) -> &'static str {
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! {
        static CACHE: RefCell<HashMap<(usize, u32), &'static str>> = RefCell::new(HashMap::new());
    }
    let text: &'static str = CACHE.with(|c| {
        let key = (blob.as_ptr() as usize, block);
        let mut cache = c.borrow_mut();
        if let Some(hit) = cache.get(&key) {
            return *hit;
        }
        let word = |at: usize| -> usize {
            u32::from_le_bytes(
                blob.get(at..at + 4).unwrap_or(&[0; 4]).try_into().unwrap_or([0; 4]),
            ) as usize
        };
        let nblocks = word(0);
        let mut off = 4 + 4 * nblocks;
        for i in 0..block as usize {
            off += word(4 + 4 * i);
        }
        let compressed = blob.get(off..off + word(4 + 4 * block as usize)).unwrap_or(&[]);
        let raw = match miniz_oxide::inflate::decompress_to_vec(compressed) {
            Ok(r) => r,
            Err(_) => return "",
        };
        let owned = match String::from_utf8(raw) {
            Ok(s) => s,
            Err(_) => return "",
        };
        let text: &'static str = Box::leak(owned.into_boxed_str());
        cache.insert(key, text);
        text
    });
    text.get(start as usize..end as usize).unwrap_or_default()
}

// 中文函数文档（有序二分索引 + 压缩块）。
include!("../../data/functions.rs");
// 未收录中文翻译的内置函数，保留 php/doc-en 官方英文原文。
include!("../../data/functions_en.rs");
// 内置常量文档（中英双表）。
include!("../../data/constants.rs");
include!("../../data/constants_en.rs");
// PHP 内置函数名单，用于兜底判断。
include!("../../data/builtins.rs");

/// 中文卡片署名（CC BY 3.0+）。
const ATTRIBUTION_ZH: &str = "\n\n---\nPHP 手册中文译本 · PHP Documentation Group 与中文翻译小组（CC BY 3.0+）\n\n内容取自官方仓库 php/doc-zh 的对应函数页；签名与行为以当前官方手册为准。";
/// 英文原文卡片署名。
const ATTRIBUTION_EN: &str = "\n\n---\nPHP Manual · PHP Documentation Group（CC BY 3.0+）\n\n未收录中文翻译，以上为 php/doc-en 官方英文原文；签名与行为以当前官方手册为准。";

/// 内置函数中文文档。
pub fn document_for(name: &str) -> Option<&'static str> {
    let at = DOCUMENTS.binary_search_by_key(&name, |(key, _, _, _)| *key).ok()?;
    let (_, block, start, end) = *DOCUMENTS.get(at)?;
    Some(z_entry(FUNCTIONS_Z, block, start, end))
}

/// 内置函数英文原文。
pub fn original_for(name: &str) -> Option<&'static str> {
    let at = DOCUMENTS_EN.binary_search_by_key(&name, |(key, _, _, _)| *key).ok()?;
    let (_, block, start, end) = *DOCUMENTS_EN.get(at)?;
    Some(z_entry(FUNCTIONS_EN_Z, block, start, end))
}

/// 内置常量中文文档。
pub fn constant_for(name: &str) -> Option<&'static str> {
    let at = CONSTANTS.binary_search_by_key(&name, |(key, _, _, _)| *key).ok()?;
    let (_, block, start, end) = *CONSTANTS.get(at)?;
    Some(z_entry(CONSTANTS_Z, block, start, end))
}

/// 内置常量英文原文。
fn constant_original_for(name: &str) -> Option<&'static str> {
    let at = CONSTANTS_EN.binary_search_by_key(&name, |(key, _, _, _)| *key).ok()?;
    let (_, block, start, end) = *CONSTANTS_EN.get(at)?;
    Some(z_entry(CONSTANTS_EN_Z, block, start, end))
}

/// 已翻译为中文的内置函数数量。
pub fn translated_count() -> usize {
    DOCUMENTS.len()
}

/// 是否为 PHP 内置函数名。
pub fn is_builtin(name: &str) -> bool {
    BUILTIN_NAMES.binary_search(&name).is_ok()
}

/// 注记、项目内用法与相关函数段：接在正文后、署名前（无内容时原样返回）。
fn with_notes(name: &str, body: &str, usages: Option<&str>) -> String {
    let mut out = body.to_string();
    if let Some(notes) = crate::content::notes::notes_block(name) {
        out.push_str("\n\n");
        out.push_str(&notes);
    }
    if let Some(usages) = usages {
        out.push_str("\n\n");
        out.push_str(usages);
    }
    if let Some(related) = crate::content::notes::related_line(name) {
        out.push_str("\n\n");
        out.push_str(&related);
    }
    out
}

/// PHP 官方手册入口行（函数名连字符化，常量名小写连字符化）。
fn manual_line(name: &str, kind: &str) -> String {
    let slug = name.replace('_', "-").to_ascii_lowercase();
    format!("\n\n[PHP 官方手册](https://www.php.net/manual/zh/{kind}.{slug}.php)")
}

/// 内置函数/常量的正文选择：优先中文，开关开启时未翻译的显示英文原文。
///
/// `hide_lsp` 为 true 时未译条目也出卡（英文原文/手册入口）；`builtin` 为内置函数时给出手册兜底；
/// `usages` 为「项目内用法」段（见 `content::usages`）。
pub fn pick_content(
    name: &str,
    zh: Option<&str>,
    en: Option<&str>,
    hide_lsp: bool,
    builtin: bool,
    usages: Option<&str>,
) -> Option<String> {
    if let Some(translated) = zh {
        return Some(format!(
            "{}{}{ATTRIBUTION_ZH}",
            with_notes(name, translated, usages),
            manual_line(name, "function")
        ));
    }
    if !hide_lsp { return None; }
    if let Some(original) = en {
        return Some(format!(
            "{}{}{ATTRIBUTION_EN}",
            with_notes(name, original, usages),
            manual_line(name, "function")
        ));
    }
    if builtin { return Some(with_notes(name, &fallback_markdown(name), usages)); }
    None
}

/// 是否为已收录的内置常量（中文或英文表任一命中）。
pub fn is_constant(name: &str) -> bool {
    constant_for(name).is_some() || constant_original_for(name).is_some()
}

/// 内置常量卡片：优先中文，开关开启时未翻译的显示英文原文（含提示段、用法样例与手册入口）。
pub fn constant_content(name: &str, hide_lsp: bool, usages: Option<&str>) -> Option<String> {
    if let Some(translated) = constant_for(name) {
        return Some(format!(
            "{}{}{ATTRIBUTION_ZH}",
            with_notes(name, translated, usages),
            manual_line(name, "constant")
        ));
    }
    if !hide_lsp { return None; }
    constant_original_for(name).map(|original| {
        format!(
            "{}{}{ATTRIBUTION_EN}",
            with_notes(name, original, usages),
            manual_line(name, "constant")
        )
    })
}

/// 兜底：内置函数既无译文也无原文时，给出官方中文手册入口。
pub fn fallback_markdown(name: &str) -> String {
    let manual = format!("https://www.php.net/manual/zh/function.{}.php", name.replace('_', "-"));
    format!("**`{name}`**（暂未收录文档）\n\n[PHP 官方中文手册]({manual})")
}

/// 超全局变量条目：`(名称, 类型, 中文说明)`。
pub type SuperglobalEntry = (&'static str, &'static str, &'static str);

/// PHP 超全局变量表（数据与逻辑分离，新增项只改表）。
pub const SUPERGLOBALS: &[SuperglobalEntry] = &[
    ("GLOBALS", "array", "全局变量表"),
    ("_COOKIE", "array", "HTTP Cookie"),
    ("_ENV", "array", "环境变量"),
    ("_FILES", "array", "上传文件"),
    ("_GET", "array", "HTTP GET 参数"),
    ("_POST", "array", "HTTP POST 参数"),
    ("_REQUEST", "array", "请求参数（GET/POST/Cookie 合并）"),
    ("_SERVER", "array", "执行环境与请求信息"),
    ("_SESSION", "array", "会话数据"),
];

/// PHP 超全局变量简卡：类型维度与官方手册入口。
pub fn superglobal_card(name: &str) -> Option<String> {
    let (_, kind, summary) = SUPERGLOBALS.iter().find(|(n, _, _)| *n == name)?;
    let manual = "https://www.php.net/manual/zh/reserved.variables.php";
    Some(format!("**`{name}`**\n\n类型：`{kind}` · {summary}\n\n[PHP 官方中文手册]({manual})"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing)] // 测试断言的固定下标（表相邻项 pair[0]/pair[1]）
    use super::*;


    #[test]
    fn generated_table_is_nonempty_sorted_and_bounded() {
        assert!(DOCUMENTS.len() >= 5);
        assert!(DOCUMENTS.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(DOCUMENTS_EN.len() >= 100, "英文原文兜底表应有内容");
        assert!(DOCUMENTS_EN.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(BUILTIN_NAMES.len() >= 1000);
        assert!(BUILTIN_NAMES.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn tables_round_trip_every_entry() {
        // 全表回环（0.5.27 数据压缩的安全网）：每条都解得出来、内容非空——
        // 块边界、空块、头解析错误都由这条兜住。
        for (key, _, _, _) in DOCUMENTS {
            let body = document_for(key).unwrap_or_else(|| panic!("中文表解不出 {key}"));
            assert!(!body.is_empty(), "{key} 中文内容为空");
        }
        for (key, _, _, _) in DOCUMENTS_EN {
            assert!(original_for(key).is_some(), "英文表解不出 {key}");
        }
        for (key, _, _, _) in CONSTANTS {
            assert!(constant_for(key).is_some(), "常量中文表解不出 {key}");
        }
        for (key, _, _, _) in CONSTANTS_EN {
            assert!(constant_original_for(key).is_some(), "常量英文表解不出 {key}");
        }
    }

    #[test]
    fn representative_functions_have_chinese_documents() {
        for name in ["strlen", "strpos", "array_map", "json_encode", "mb_strlen"] {
            let text = document_for(name).unwrap_or_else(|| panic!("缺失文档：{name}"));
            assert!(text.chars().any(|c| ('\u{3400}'..='\u{9fff}').contains(&c)));
            assert!(text.starts_with("```php"), "应以签名置顶：{name}");
            assert!(text.contains("**") && text.contains("### 说明"), "应含中文标题与章节：{name}");
            assert!(is_builtin(name), "应登记为内置函数：{name}");
            assert!(original_for(name).is_none(), "已翻译条目不应进原文表：{name}");
        }
        assert!(document_for("not_a_real_php_builtin_987654").is_none());
    }

    #[test]
    fn picks_chinese_first_then_english_when_hidden() {
        assert!(pick_content("strlen", Some("中"), Some("en"), false, true, None).unwrap().contains("中"));
        assert!(pick_content("strlen", None, Some("en"), true, true, None).unwrap().contains("en"));
        assert!(pick_content("strlen", None, None, true, true, None).unwrap().contains("手册"));
        assert!(pick_content("strlen", None, None, false, true, None).is_none());
    }

    #[test]
    fn fallback_shows_original_or_link_only_when_hide_enabled() {
        let original = pick_content("array_find", None, Some("English body"), true, true, None).unwrap();
        assert!(original.contains("未收录中文翻译"));
        assert!(original.contains("English body"));
        assert!(pick_content("my_helper", None, Some("English body"), false, false, None).is_none());
        let link = pick_content("strlen", None, None, true, true, None).unwrap();
        assert!(link.contains("暂未收录文档"));
        assert!(link.contains("https://www.php.net/manual/zh/function.strlen.php"));
        assert!(pick_content("my_helper", None, None, true, false, None).is_none());
    }


    #[test]
    fn constant_cards_prefer_chinese_and_handle_misses() {
        let zh = constant_content("SORT_ASC", false, None).expect("中文常量缺失");
        assert!(zh.chars().any(|c| ('\u{3400}'..='\u{9fff}').contains(&c)));
        assert!(constant_for("SORT_ASC").is_some());
        assert!(constant_content("NOT_A_REAL_CONST_XYZ", true, None).is_none());
    }

    #[test]
    fn superglobal_cards_show_type_dimension() {
        let card = superglobal_card("_SERVER").unwrap();
        assert!(card.contains("**`_SERVER`**"));
        assert!(card.contains("类型：`array`"));
        assert!(card.contains("reserved.variables.php"));
        assert!(superglobal_card("_NOT_A_SUPERGLOBAL").is_none());
    }

    #[test]
    fn builtin_cards_append_notes_and_related() {
        let md5 = pick_content("md5", Some("正文"), None, false, true, Some("### 项目内用法\n\n- x")).unwrap();
        assert!(md5.contains("### 提示"), "{md5}");
        assert!(md5.contains("**陷阱**：勿用于密码哈希"), "{md5}");
        assert!(md5.contains("相关："), "{md5}");
        assert!(md5.contains("`password_hash`"), "{md5}");
        assert!(md5.contains("### 项目内用法"), "{md5}");
        assert!(
            md5.find("### 提示").unwrap() < md5.find("### 项目内用法").unwrap()
                && md5.find("### 项目内用法").unwrap() < md5.find("PHP 手册中文译本").unwrap(),
            "提示 → 用法 → 署名 的顺序"
        );
        let plain = pick_content("strval", Some("正文"), None, false, true, None).unwrap();
        assert!(!plain.contains("### 提示"), "无注记函数不加提示段：{plain}");
        assert!(!plain.contains("相关："), "{plain}");
    }

    #[test]
    fn cards_carry_manual_links_and_constant_notes() {
        let card = pick_content("md5", Some("正文"), None, false, true, None).unwrap();
        assert!(card.contains("[PHP 官方手册](https://www.php.net/manual/zh/function.md5.php)"), "{card}");
        let const_card = constant_content("SORT_STRING", true, Some("### 项目内用法\n\n- `a.php:1` `x`")).expect("SORT_STRING 应出常量卡");
        assert!(const_card.contains("**陷阱**：按字符串比较数值会错序"), "{const_card}");
        assert!(const_card.contains("constant.sort-string.php"), "{const_card}");
        assert!(const_card.contains("相关："), "常量也接相关组：{const_card}");
        assert!(const_card.contains("### 项目内用法"), "常量也接用法样例：{const_card}");
        assert!(
            const_card.find("### 项目内用法").unwrap() < const_card.find("PHP 手册中文译本").unwrap(),
            "用法段应在署名之前"
        );
    }
}
