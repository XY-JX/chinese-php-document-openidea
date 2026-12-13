//! PHP 弃用/移除函数表：诊断提示 + 中文替代建议。

/// 一个弃用条目：移除版本、替代建议。
pub struct DeprecatedInfo {
    pub since: &'static str,
    pub replacement: &'static str,
}

/// PHP 弃用/移除函数（大小写不敏感查表）。
///
/// 只收录常用、确有替代方案的项；`since` 为「自 PHP X.Y 起弃用/移除」。
pub fn deprecated_function(name: &str) -> Option<DeprecatedInfo> {
    let entry = match name.to_ascii_lowercase().as_str() {
        // PHP 8.x 移除
        "each" => ("PHP 8.0 起移除", "用 foreach 遍历数组"),
        "create_function" => ("PHP 8.0 起移除", "用匿名函数 function() {} 替代"),
        "money_format" => ("PHP 8.0 起移除", "用 number_format() 或 intl 扩展"),
        "restore_include_path" => ("PHP 8.0 起移除", "用 ini_restore('include_path')"),
        "hebrevc" => ("PHP 8.0 起移除", "用 nl2br(hebrev())"),
        "convert_cyr_string" => ("PHP 8.0 起移除", "用 mb_convert_encoding() 或 iconv()"),
        "get_magic_quotes_gpc" => ("PHP 8.0 起移除", "魔术引号已移除，直接读取输入"),
        "get_magic_quotes_runtime" => ("PHP 8.0 起移除", "魔术引号已移除"),
        // PHP 7.x 移除
        "mysql_query" => ("PHP 7.0 起移除", "用 PDO 或 mysqli"),
        "mysql_connect" => ("PHP 7.0 起移除", "用 PDO 或 mysqli"),
        "mysql_fetch_array" => ("PHP 7.0 起移除", "用 PDO::fetch() 或 mysqli_fetch_assoc()"),
        "mysql_fetch_assoc" => ("PHP 7.0 起移除", "用 PDO::fetch() 或 mysqli_fetch_assoc()"),
        "mysql_real_escape_string" => ("PHP 7.0 起移除", "用 PDO::quote() 或 mysqli_real_escape_string()"),
        "mysql_select_db" => ("PHP 7.0 起移除", "用 PDO DSN 或 mysqli_select_db()"),
        "ereg" => ("PHP 7.0 起移除", "用 preg_match()"),
        "eregi" => ("PHP 7.0 起移除", "用 preg_match('/i')"),
        "ereg_replace" => ("PHP 7.0 起移除", "用 preg_replace()"),
        "split" => ("PHP 7.0 起移除", "用 explode() 或 preg_split()"),
        "spliti" => ("PHP 7.0 起移除", "用 explode() 或 preg_split()"),
        "join" => ("PHP 7.4 起弃用（别名）", "用 implode()（join 是它的别名）"),
        // PHP 8.x 弃用（仍可用但会告警）
        "utf8_encode" => ("PHP 8.2 起弃用", "用 mb_convert_encoding($s, 'UTF-8', 'ISO-8859-1')"),
        "utf8_decode" => ("PHP 8.2 起弃用", "用 mb_convert_encoding($s, 'ISO-8859-1', 'UTF-8')"),
        "strftime" => ("PHP 8.1 起弃用", "用 DateTime::format() 或 IntlDateFormatter"),
        "gmstrftime" => ("PHP 8.1 起弃用", "用 DateTime::format()"),
        "strptime" => ("PHP 8.1 起弃用", "用 DateTime::createFromFormat()"),
        "quotemeta" => ("PHP 8.4 起弃用", "用 preg_quote()"),
        "get_class" => ("PHP 8.3 起弃用（无参调用）", "用 $obj::class 或 get_class($obj) 显式传参"),
        // 更多 8.x 弃用/移除
        "libxml_disable_entity_loader" => ("PHP 8.0 起弃用", "实体加载默认开启，移除该调用即可"),
        "xmlrpc_encode" => ("PHP 8.0 起移除", "用 json_encode() 或专用 XML-RPC 库"),
        "xmlrpc_decode" => ("PHP 8.0 起移除", "用 json_decode() 或专用 XML-RPC 库"),
        "mbereg" => ("PHP 8.0 起移除（别名）", "用 mb_ereg()"),
        "mberegi" => ("PHP 8.0 起移除（别名）", "用 mb_eregi()"),
        "fgetss" => ("PHP 7.3 弃用 / 8.0 移除", "用 fgets() 加 strip_tags()"),
        "convert_uudecode" => ("PHP 8.4 起弃用", "用 base64_decode() 或第三方 uuencode 库"),
        "mbereg_search_getpos" => ("PHP 8.0 起移除", "用 mb_ereg_search_getpos()"),
        "mbregex_encoding" => ("PHP 8.0 起移除（别名）", "用 mb_regex_encoding()"),
        "mysqli_execute" => ("PHP 8.1 起弃用（别名）", "用 mysqli_stmt_execute()"),
        "oci_free_cursor" => ("PHP 8.0 起移除", "游标由 OCI8 自动释放，直接移除调用"),
        "odbc_do" => ("PHP 8.0 起移除（别名）", "用 odbc_exec()"),
        "pg_clientencoding" => ("PHP 8.0 起移除（别名）", "用 pg_client_encoding()"),
        "pg_last_oid" => ("PHP 8.0 起移除", "用 pg_last_oid() 的替代：PDO lastInsertId() 或 RETURNING"),
        "snmpwalkoid" => ("PHP 8.0 起移除", "用 snmprealwalk()"),
        "socket_get_option" => ("PHP 8.0 起弃用（别名）", "用 socket_get_option() 的新写法或 stream_context_get_option()"),
        "sodium_crypto_box_seal_open" => ("PHP 8.2 起弃用（别名）", "用 sodium_crypto_box_seal_open() 的正式名"),
        "xslt_set_encoding" => ("PHP 8.0 起移除", "用 XSLTProcessor::setParameter() 或输出编码声明"),
        _ => return None,
    };
    Some(DeprecatedInfo { since: entry.0, replacement: entry.1 })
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
}
