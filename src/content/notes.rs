//! 卡片注记表：陷阱提示、版本行为、参数速查、相关函数。
//!
//! 数据与逻辑分离：新增项只改表不改逻辑；函数名小写存储，查表大小写不敏感。
//! 只记手册正文常不突出、但对写代码有直接影响的事实（安全陷阱、跨版本行为差异、
//! 每次都要另查的参数写法），与弃用表（`deprecated`）互补。

/// 陷阱提示：`(名称, 提示)`，安全/易错用法（函数与常量同表，名字不冲突）。
pub const CAUTIONS: &[(&str, &str)] = &[
    ("assert", "勿传字符串参数（7.2 起废弃代码执行语义），只断言布尔表达式"),
    ("crypt", "勿用于新代码的密码存储，用 password_hash()"),
    ("extract", "勿用于用户输入（变量覆盖），显式解构或用 compact()"),
    ("file_get_contents", "URL 来自用户输入时注意 SSRF（allow_url_fopen），先校验协议与主机"),
    ("header", "任何输出（含 BOM 与警告）之后调用会 headers already sent"),
    ("md5", "勿用于密码哈希，用 password_hash()"),
    ("mt_rand", "勿用于令牌/密钥等安全场景，用 random_int() / random_bytes()"),
    ("parse_str", "不传第二参数会注册变量（变量覆盖），务必 parse_str($s, $out)"),
    ("php_eol", "平台相关换行；HTTP 头/协议输出写死 \\r\\n，别依赖它"),
    ("php_int_max", "32 位平台为 2^31-1；整数溢出静默变 float，大数运算用 GMP/BCMath"),
    ("preg_match", "用户输入进模式串注意 ReDoS 与定界符注入，动态片段用 preg_quote()"),
    ("preg_match_all", "用户输入进模式串注意 ReDoS 与定界符注入，动态片段用 preg_quote()"),
    ("preg_replace", "用户输入进模式串注意 ReDoS 与定界符注入，动态片段用 preg_quote()"),
    ("rand", "勿用于令牌/密钥等安全场景，用 random_int() / random_bytes()"),
    ("serialize", "勿序列化不可信数据后回传反序列化（对象注入），跨边界用 json_encode()"),
    ("setcookie", "须在任何输出之前调用，否则 headers already sent"),
    ("sha1", "勿用于密码哈希，用 password_hash()"),
    ("sort_string", "按字符串比较数值会错序（'10' 排在 '9' 前），数值数组用 SORT_NUMERIC"),
    ("unserialize", "勿反序列化不可信数据（对象注入），必须时限定 allowed_classes"),
];

/// 版本行为注记：`(函数名, 注记)`，跨 PHP 版本的返回值/参数/默认值变化。
pub const VERSION_NOTES: &[(&str, &str)] = &[
    ("array_key_exists", "8.0 起不能查对象属性，用 property_exists() 或 isset()"),
    ("array_merge", "8.0 起可无参调用并返回 []（此前警告并返回 null）"),
    ("count", "8.0 起不可数类型抛 TypeError（此前警告并返回 1）"),
    ("explode", "8.0 起空分隔符抛 ValueError（此前警告并返回 false）"),
    ("htmlspecialchars", "8.1 起默认 ENT_QUOTES | ENT_SUBSTITUTE（此前 ENT_COMPAT），引号转义行为有变"),
    ("implode", "7.4 弃用、8.0 移除「数组在前」的老参数顺序，只用 implode($glue, $pieces)"),
    ("json_decode", "失败返回 null，与 JSON 的 null 区分用 json_last_error()"),
    ("rand", "7.1 起与 mt_rand() 同序列（别名）"),
    ("substr", "8.0 起越界或长度不足返回空字符串（此前返回 false）"),
];

/// 参数速查：`(名称, 速查行)`，省掉每次另开网页查的参数写法。
pub const CHEATSHEETS: &[(&str, &str)] = &[
    ("date", "格式串：`Y-m-d` · `H:i:s` · `Y-m-d H:i:s` · `u`（毫秒）· `e`（时区）· `D`/`l`（星期）"),
    ("gmdate", "格式串同 date()：`Y-m-d` · `H:i:s` · `u`（毫秒）· `e`（时区）"),
    ("json_throw_on_error", "json_decode 传它：失败抛 JsonException，替代 json_last_error() 判断"),
    ("number_format", "参数序：number_format($n, 小数位, 小数点, 千分位)"),
    ("php_version_id", "整数版本号：8.4 → 80400，比字符串 version_compare 可靠"),
    ("preg_match", "模式：`\\d` `\\w` `\\s` · `^`/`$` · `(?:…)` · `(?P<name>…)` · `{2,}`"),
    ("preg_replace", "模式同 preg_match()；定界符 `/…/`，含 `/` 时改用 `#…#`"),
    ("printf", "占位符：`%s` · `%d` · `%.2f` · `%x` · `%%`（字面百分号）"),
    ("sprintf", "占位符：`%s` · `%d` · `%.2f` · `%x` · `%%`（字面百分号）"),
    ("str_pad", "方向常量：`STR_PAD_LEFT` · `STR_PAD_RIGHT`（默认）· `STR_PAD_BOTH`"),
    ("strtr", "两种形态：strtr($s, $from, $to) 逐字符 · strtr($s, [\"a\"=>\"b\"]) 映射表"),
    ("strtotime", "相对写法：`+1 day` · `next monday` · `last day of this month`"),
];

/// 相关函数组：同组互为替代/配套，卡片列出本组其他成员（只读名字，悬停即可看卡）。
pub const RELATED_GROUPS: &[&[&str]] = &[
    &["str_replace", "str_ireplace", "substr_replace", "strtr", "preg_replace"],
    &["preg_match", "preg_match_all", "preg_replace", "preg_split"],
    &["json_encode", "json_decode", "json_last_error", "json_last_error_msg"],
    &["implode", "explode", "join", "str_split"],
    &["array_map", "array_filter", "array_reduce", "array_walk"],
    &["in_array", "array_search", "array_key_exists", "array_keys"],
    &["date", "gmdate", "mktime", "strtotime"],
    &["file_get_contents", "file", "readfile", "fopen"],
    &["md5", "sha1", "hash", "password_hash", "password_verify"],
    &["strlen", "mb_strlen", "iconv_strlen"],
    &["substr", "mb_substr", "iconv_substr"],
    &["sprintf", "printf", "vsprintf", "sscanf"],
    &["header", "setcookie", "setrawcookie", "http_response_code"],
    &["count", "sizeof", "array_count_values"],
    &["sort_regular", "sort_numeric", "sort_string", "sort_locale_string", "sort_natural"],
    &["php_int_max", "php_int_min"],
];

fn lookup(table: &'static [(&'static str, &'static str)], name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    table.iter().find(|(n, _)| *n == lower).map(|&(_, text)| text)
}

/// 卡片「提示」段：陷阱、版本行为、参数速查（都没有时 `None`）。
pub fn notes_block(name: &str) -> Option<String> {
    let mut rows: Vec<String> = Vec::new();
    if let Some(text) = lookup(CAUTIONS, name) {
        rows.push(format!("- **陷阱**：{text}"));
    }
    if let Some(text) = lookup(VERSION_NOTES, name) {
        rows.push(format!("- **版本**：{text}"));
    }
    if let Some(text) = lookup(CHEATSHEETS, name) {
        rows.push(format!("- **速查**：{text}"));
    }
    (!rows.is_empty()).then(|| format!("### 提示\n\n{}", rows.join("\n")))
}

/// 相关函数行：本函数所在组的其他成员（不在任何组时 `None`）。
pub fn related_line(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let group = RELATED_GROUPS.iter().find(|g| g.iter().any(|n| *n == lower))?;
    let others: Vec<String> = group.iter().filter(|n| **n != lower).map(|n| format!("`{n}`")).collect();
    (!others.is_empty()).then(|| format!("相关：{}", others.join(" · ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_is_case_insensitive_and_exact() {
        assert!(lookup(CAUTIONS, "MD5").is_some(), "应大小写不敏感");
        assert!(lookup(VERSION_NOTES, "substr").is_some());
        assert!(lookup(CAUTIONS, "md5_final").is_none(), "不做前缀匹配");
        assert!(lookup(CHEATSHEETS, "strlen").is_none());
    }

    #[test]
    fn notes_block_assembles_all_kinds() {
        let substr = notes_block("substr").expect("substr 应有版本注记");
        assert!(substr.starts_with("### 提示"));
        assert!(substr.contains("**版本**：8.0 起越界"), "{substr}");
        let md5 = notes_block("md5").expect("md5 应有陷阱提示");
        assert!(md5.contains("**陷阱**：勿用于密码哈希"), "{md5}");
        let date = notes_block("date").expect("date 应有速查");
        assert!(date.contains("**速查**：格式串"), "{date}");
        assert!(notes_block("strval").is_none(), "无注记的函数不出提示段");
    }

    #[test]
    fn related_line_lists_group_others_not_self() {
        let line = related_line("substr_replace").unwrap();
        assert!(line.contains("`str_replace`"), "{line}");
        assert!(line.contains("`preg_replace`"), "{line}");
        assert!(!line.contains("`substr_replace`"), "不列自己：{line}");
        assert!(related_line("strval").is_none());
    }

    #[test]
    fn tables_are_well_formed() {
        for (table, label) in [CAUTIONS, VERSION_NOTES, CHEATSHEETS].iter().zip(["陷阱", "版本", "速查"]) {
            let mut seen = std::collections::BTreeSet::new();
            for (name, text) in *table {
                assert!(seen.insert(*name), "{label}表重复条目：{name}");
                assert!(!text.is_empty(), "{label}表 {name} 提示为空");
                assert_eq!(*name, name.to_ascii_lowercase(), "{label}表 {name} 应小写存储");
            }
        }
        for group in RELATED_GROUPS {
            assert!(group.len() >= 2, "相关组至少两个成员：{group:?}");
            let mut seen = std::collections::BTreeSet::new();
            for name in *group {
                assert!(seen.insert(*name), "相关组重复成员：{name}");
            }
        }
    }
}
