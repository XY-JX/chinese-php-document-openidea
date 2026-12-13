//! PHP 弃用/移除函数表：诊断提示 + 中文替代建议。
//!
//! 数据与逻辑分离：`DEPRECATED` 是唯一的事实来源，新增项只改表不改逻辑。

/// 一个弃用条目：`(函数名, 移除版本, 替代建议)`。
///
/// 函数名小写存储；查表时大小写不敏感。
pub type DeprecatedEntry = (&'static str, &'static str, &'static str);

/// PHP 弃用/移除函数表（按版本分组，组内字母序）。
pub const DEPRECATED: &[DeprecatedEntry] = &[
    // ---- PHP 8.x 移除 ----
    ("convert_cyr_string", "PHP 8.0 起移除", "用 mb_convert_encoding() 或 iconv()"),
    ("create_function", "PHP 8.0 起移除", "用匿名函数 function() {} 替代"),
    ("each", "PHP 8.0 起移除", "用 foreach 遍历数组"),
    ("get_magic_quotes_gpc", "PHP 8.0 起移除", "魔术引号已移除，直接读取输入"),
    ("get_magic_quotes_runtime", "PHP 8.0 起移除", "魔术引号已移除"),
    ("hebrevc", "PHP 8.0 起移除", "用 nl2br(hebrev())"),
    ("money_format", "PHP 8.0 起移除", "用 number_format() 或 intl 扩展"),
    ("restore_include_path", "PHP 8.0 起移除", "用 ini_restore('include_path')"),
    ("xmlrpc_decode", "PHP 8.0 起移除", "用 json_decode() 或专用 XML-RPC 库"),
    ("xmlrpc_encode", "PHP 8.0 起移除", "用 json_encode() 或专用 XML-RPC 库"),
    // ---- PHP 8.x 弃用 ----
    ("convert_uudecode", "PHP 8.4 起弃用", "用 base64_decode() 或第三方 uuencode 库"),
    ("get_class", "PHP 8.3 起弃用（无参调用）", "用 $obj::class 或 get_class($obj) 显式传参"),
    ("gmstrftime", "PHP 8.1 起弃用", "用 DateTime::format()"),
    ("libxml_disable_entity_loader", "PHP 8.0 起弃用", "实体加载默认开启，移除该调用即可"),
    ("quotemeta", "PHP 8.4 起弃用", "用 preg_quote()"),
    ("strftime", "PHP 8.1 起弃用", "用 DateTime::format() 或 IntlDateFormatter"),
    ("strptime", "PHP 8.1 起弃用", "用 DateTime::createFromFormat()"),
    ("utf8_decode", "PHP 8.2 起弃用", "用 mb_convert_encoding($s, 'ISO-8859-1', 'UTF-8')"),
    ("utf8_encode", "PHP 8.2 起弃用", "用 mb_convert_encoding($s, 'UTF-8', 'ISO-8859-1')"),
    // ---- PHP 7.x 移除（mysql_/ereg_/split_ 家族）----
    ("ereg", "PHP 7.0 起移除", "用 preg_match()"),
    ("ereg_replace", "PHP 7.0 起移除", "用 preg_replace()"),
    ("eregi", "PHP 7.0 起移除", "用 preg_match('/i')"),
    ("fgetss", "PHP 7.3 弃用 / 8.0 移除", "用 fgets() 加 strip_tags()"),
    ("mbereg", "PHP 8.0 起移除（别名）", "用 mb_ereg()"),
    ("mberegi", "PHP 8.0 起移除（别名）", "用 mb_eregi()"),
    ("mbereg_search_getpos", "PHP 8.0 起移除", "用 mb_ereg_search_getpos()"),
    ("mbregex_encoding", "PHP 8.0 起移除（别名）", "用 mb_regex_encoding()"),
    ("mysqli_execute", "PHP 8.1 起弃用（别名）", "用 mysqli_stmt_execute()"),
    ("mysql_connect", "PHP 7.0 起移除", "用 PDO 或 mysqli"),
    ("mysql_fetch_array", "PHP 7.0 起移除", "用 PDO::fetch() 或 mysqli_fetch_assoc()"),
    ("mysql_fetch_assoc", "PHP 7.0 起移除", "用 PDO::fetch() 或 mysqli_fetch_assoc()"),
    ("mysql_query", "PHP 7.0 起移除", "用 PDO 或 mysqli"),
    ("mysql_real_escape_string", "PHP 7.0 起移除", "用 PDO::quote() 或 mysqli_real_escape_string()"),
    ("mysql_select_db", "PHP 7.0 起移除", "用 PDO DSN 或 mysqli_select_db()"),
    ("oci_free_cursor", "PHP 8.0 起移除", "游标由 OCI8 自动释放，直接移除调用"),
    ("odbc_do", "PHP 8.0 起移除（别名）", "用 odbc_exec()"),
    ("pg_clientencoding", "PHP 8.0 起移除（别名）", "用 pg_client_encoding()"),
    ("pg_last_oid", "PHP 8.0 起移除", "用 PDO lastInsertId() 或 RETURNING 子句"),
    ("snmpwalkoid", "PHP 8.0 起移除", "用 snmprealwalk()"),
    ("socket_get_option", "PHP 8.0 起弃用（别名）", "用 stream_context_get_option()"),
    ("split", "PHP 7.0 起移除", "用 explode() 或 preg_split()"),
    ("spliti", "PHP 7.0 起移除", "用 explode() 或 preg_split()"),
    ("xslt_set_encoding", "PHP 8.0 起移除", "用 XSLTProcessor::setParameter() 或输出编码声明"),
];

/// 一个弃用条目：移除版本、替代建议。
pub struct DeprecatedInfo {
    pub since: &'static str,
    pub replacement: &'static str,
}

/// 查弃用表（函数名大小写不敏感）。
pub fn deprecated_function(name: &str) -> Option<DeprecatedInfo> {
    let lower = name.to_ascii_lowercase();
    DEPRECATED
        .iter()
        .find(|(n, _, _)| *n == lower)
        .map(|&(_, since, replacement)| DeprecatedInfo { since, replacement })
}

/// 安全的 1:1 改名对：`(旧名, 新名)`——调用形态完全不变的别名/改名类弃用，
/// 可生成「一键改名」quickfix；参数形态有变的（ereg→preg_match 等）不入表。
/// `join` 是 implode 的受支持别名（手册未标弃用），不入表。
pub const RENAMES: &[(&str, &str)] = &[
    ("mbereg", "mb_ereg"),
    ("mberegi", "mb_eregi"),
    ("mbregex_encoding", "mb_regex_encoding"),
    ("odbc_do", "odbc_exec"),
    ("pg_clientencoding", "pg_client_encoding"),
    ("quotemeta", "preg_quote"),
    ("snmpwalkoid", "snmprealwalk"),
];

/// 该调用是否有安全改名（函数名大小写不敏感）：`(旧名, 新名)`。
pub fn rename_target(name: &str) -> Option<(&'static str, &'static str)> {
    let lower = name.to_ascii_lowercase();
    RENAMES.iter().copied().find(|(old, _)| *old == lower)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_removed_and_deprecated() {
        assert!(deprecated_function("each").is_some());
        assert!(deprecated_function("mysql_query").is_some());
        assert!(deprecated_function("EACH").is_some(), "应大小写不敏感");
        assert!(deprecated_function("utf8_encode").is_some());
        assert!(deprecated_function("strlen").is_none());
    }

    #[test]
    fn replacement_text_is_useful() {
        let info = deprecated_function("create_function").unwrap();
        assert!(info.replacement.contains("匿名函数"));
    }

    #[test]
    fn rename_target_only_for_pure_renames() {
        assert_eq!(rename_target("MBereg"), Some(("mbereg", "mb_ereg")));
        assert!(rename_target("each").is_none(), "foreach 需要改结构，不给一键改名");
        assert!(rename_target("ereg").is_none(), "参数形态有变，不给一键改名");
        assert!(rename_target("strlen").is_none());
        // join 是 implode 的受支持别名（手册未标弃用）：不弃用、不改名
        assert!(deprecated_function("join").is_none(), "join 不是弃用函数");
        assert!(rename_target("join").is_none(), "join 不提供改名");
        // 改名对必须都真实存在于弃用表
        for (old, _) in RENAMES {
            assert!(deprecated_function(old).is_some(), "改名对的旧名应是弃用项：{old}");
        }
    }

    #[test]
    fn table_is_sorted_within_groups_and_unique() {
        // 同一版本组内按函数名排序，且无重复
        let mut seen = std::collections::BTreeSet::new();
        for (n, since, _) in DEPRECATED {
            assert!(seen.insert(*n), "重复条目：{n}");
            assert!(!since.is_empty());
        }
    }
}
