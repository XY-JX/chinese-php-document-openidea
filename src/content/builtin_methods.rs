//! PHP 内置类方法文档表：`$e->getLine()`、`$dt->format()` 这类内置类成员的悬浮卡。
//!
//! 内置**函数**（strlen 等）在 `docs` 双表里，但内置**类的方法**（Exception::getLine
//! 等）既不在全局函数表也不在项目文件里——`$e->getLine()` 悬停长期无卡（0.5.28
//! 实测用户报告）。这里手工收录高频内置类方法的签名与中文一句话，
//! 覆盖 Exception/Error/Throwable 族、DateTime、PDO/PDOStatement、mysqli、
//! Closure、Generator、ArrayObject、SplFileInfo——真实项目 `$e->` / `$dt->` /
//! `$pdo->` 的绝大多数调用。
//!
//! 类族共享：Exception、Error、Throwable 暴露同一组方法，查表时归一到 `throwable`。
//! 用户类继承内置类（`class MyEx extends Exception`）由调用方传入父类链回溯命中。

/// 一条内置方法：类（小写）、方法（小写）、签名、中文一句话。
pub struct BuiltinMethod {
    pub class: &'static str,
    pub method: &'static str,
    pub signature: &'static str,
    pub summary: &'static str,
}

/// 内置类方法总表（类、方法均为小写；签名带 public 前缀便于围栏高亮）。
/// Exception/Error/Throwable 族经 [`normalize_class`] 归一到 `throwable`。
pub const BUILTIN_METHODS: &[BuiltinMethod] = &[
    // ===== Exception / Error / Throwable（查表时经类族归一） =====
    BuiltinMethod { class: "throwable", method: "getmessage", signature: "public function getMessage(): string {}", summary: "获取异常的消息内容。" },
    BuiltinMethod { class: "throwable", method: "getcode", signature: "public function getCode(): int {}", summary: "获取异常的错误代码。" },
    BuiltinMethod { class: "throwable", method: "getfile", signature: "public function getFile(): string {}", summary: "获取异常被抛出所在的文件。" },
    BuiltinMethod { class: "throwable", method: "getline", signature: "public function getLine(): int {}", summary: "获取异常被抛出的行号。" },
    BuiltinMethod { class: "throwable", method: "gettrace", signature: "public function getTrace(): array {}", summary: "获取异常发生时的调用栈数组。" },
    BuiltinMethod { class: "throwable", method: "gettraceasstring", signature: "public function getTraceAsString(): string {}", summary: "获取异常调用栈的字符串表示。" },
    BuiltinMethod { class: "throwable", method: "getprevious", signature: "public function getPrevious(): ?Throwable {}", summary: "获取上一个异常（异常链）。" },
    BuiltinMethod { class: "throwable", method: "__tostring", signature: "public function __toString(): string {}", summary: "将异常转换为字符串（类名、消息、调用栈）。" },
    // ===== DateTime / DateTimeImmutable =====
    BuiltinMethod { class: "datetime", method: "format", signature: "public function format(string $format): string {}", summary: "按指定格式格式化日期时间。" },
    BuiltinMethod { class: "datetime", method: "modify", signature: "public function modify(string $modifier): DateTime|false {}", summary: "用相对字符串修改日期时间（如 '+1 day'）。" },
    BuiltinMethod { class: "datetime", method: "add", signature: "public function add(DateInterval $interval): DateTime {}", summary: "给日期时间加上一个时间间隔。" },
    BuiltinMethod { class: "datetime", method: "sub", signature: "public function sub(DateInterval $interval): DateTime {}", summary: "从日期时间减去一个时间间隔。" },
    BuiltinMethod { class: "datetime", method: "diff", signature: "public function diff(DateTimeInterface $target, bool $absolute = false): DateInterval {}", summary: "计算两个日期时间之间的差值。" },
    BuiltinMethod { class: "datetime", method: "gettimestamp", signature: "public function getTimestamp(): int {}", summary: "获取 Unix 时间戳（秒）。" },
    BuiltinMethod { class: "datetime", method: "settimestamp", signature: "public function setTimestamp(int $timestamp): DateTime {}", summary: "按 Unix 时间戳设置日期时间。" },
    BuiltinMethod { class: "datetime", method: "getoffset", signature: "public function getOffset(): int {}", summary: "获取时区相对 UTC 的偏移秒数。" },
    BuiltinMethod { class: "datetime", method: "gettimezone", signature: "public function getTimezone(): DateTimeZone|false {}", summary: "获取当前时区。" },
    BuiltinMethod { class: "datetimeimmutable", method: "format", signature: "public function format(string $format): string {}", summary: "按指定格式格式化日期时间。" },
    BuiltinMethod { class: "datetimeimmutable", method: "modify", signature: "public function modify(string $modifier): DateTimeImmutable|false {}", summary: "用相对字符串修改日期时间，返回新对象。" },
    BuiltinMethod { class: "datetimeimmutable", method: "add", signature: "public function add(DateInterval $interval): DateTimeImmutable {}", summary: "加上时间间隔，返回新对象。" },
    BuiltinMethod { class: "datetimeimmutable", method: "sub", signature: "public function sub(DateInterval $interval): DateTimeImmutable {}", summary: "减去时间间隔，返回新对象。" },
    BuiltinMethod { class: "datetimeimmutable", method: "diff", signature: "public function diff(DateTimeInterface $target, bool $absolute = false): DateInterval {}", summary: "计算两个日期时间之间的差值。" },
    BuiltinMethod { class: "datetimeimmutable", method: "gettimestamp", signature: "public function getTimestamp(): int {}", summary: "获取 Unix 时间戳（秒）。" },
    BuiltinMethod { class: "datetimeimmutable", method: "settimestamp", signature: "public function setTimestamp(int $timestamp): DateTimeImmutable {}", summary: "按 Unix 时间戳设置日期时间，返回新对象。" },
    // ===== PDO =====
    BuiltinMethod { class: "pdo", method: "prepare", signature: "public function prepare(string $query, array $options = []): PDOStatement|false {}", summary: "预处理 SQL 语句，返回语句对象（防 SQL 注入）。" },
    BuiltinMethod { class: "pdo", method: "query", signature: "public function query(string $query, ?int $fetchMode = null): PDOStatement|false {}", summary: "执行 SQL 查询并返回结果集。" },
    BuiltinMethod { class: "pdo", method: "exec", signature: "public function exec(string $statement): int|false {}", summary: "执行 SQL 语句并返回受影响行数。" },
    BuiltinMethod { class: "pdo", method: "begintransaction", signature: "public function beginTransaction(): bool {}", summary: "开启数据库事务。" },
    BuiltinMethod { class: "pdo", method: "commit", signature: "public function commit(): bool {}", summary: "提交事务。" },
    BuiltinMethod { class: "pdo", method: "rollback", signature: "public function rollBack(): bool {}", summary: "回滚事务。" },
    BuiltinMethod { class: "pdo", method: "intransaction", signature: "public function inTransaction(): bool {}", summary: "检查是否处于事务中。" },
    BuiltinMethod { class: "pdo", method: "lastinsertid", signature: "public function lastInsertId(?string $name = null): string|false {}", summary: "获取最后插入行的 ID。" },
    BuiltinMethod { class: "pdo", method: "setattribute", signature: "public function setAttribute(int $attribute, mixed $value): bool {}", summary: "设置数据库连接属性（如错误模式）。" },
    BuiltinMethod { class: "pdo", method: "getattribute", signature: "public function getAttribute(int $attribute): mixed {}", summary: "获取数据库连接属性。" },
    BuiltinMethod { class: "pdo", method: "errorcode", signature: "public function errorCode(): ?string {}", summary: "获取上次操作的 SQLSTATE 错误码。" },
    BuiltinMethod { class: "pdo", method: "errorinfo", signature: "public function errorInfo(): array {}", summary: "获取上次操作的错误信息。" },
    // ===== PDOStatement =====
    BuiltinMethod { class: "pdostatement", method: "execute", signature: "public function execute(?array $params = null): bool {}", summary: "执行预处理语句。" },
    BuiltinMethod { class: "pdostatement", method: "fetch", signature: "public function fetch(int $mode = PDO::FETCH_DEFAULT, int $cursorOrientation = PDO::FETCH_ORI_NEXT, int $cursorOffset = 0): mixed {}", summary: "从结果集中取出一行。" },
    BuiltinMethod { class: "pdostatement", method: "fetchall", signature: "public function fetchAll(int $mode = PDO::FETCH_DEFAULT): array {}", summary: "取出结果集中的所有行。" },
    BuiltinMethod { class: "pdostatement", method: "fetchcolumn", signature: "public function fetchColumn(int $column = 0): mixed {}", summary: "取出结果集下一行的单列。" },
    BuiltinMethod { class: "pdostatement", method: "rowcount", signature: "public function rowCount(): int {}", summary: "返回受上次 SQL 语句影响的行数。" },
    BuiltinMethod { class: "pdostatement", method: "bindvalue", signature: "public function bindValue(int|string $param, mixed $value, int $type = PDO::PARAM_STR): bool {}", summary: "把值绑定到预处理语句的参数。" },
    BuiltinMethod { class: "pdostatement", method: "bindparam", signature: "public function bindParam(int|string $param, mixed &$var, int $type = PDO::PARAM_STR, int $maxLength = 0, mixed $driverOptions = null): bool {}", summary: "把变量引用绑定到预处理语句的参数。" },
    BuiltinMethod { class: "pdostatement", method: "closecursor", signature: "public function closeCursor(): bool {}", summary: "关闭游标，使语句能再次执行。" },
    BuiltinMethod { class: "pdostatement", method: "errorcode", signature: "public function errorCode(): ?string {}", summary: "获取上次操作的 SQLSTATE 错误码。" },
    BuiltinMethod { class: "pdostatement", method: "errorinfo", signature: "public function errorInfo(): array {}", summary: "获取上次操作的错误信息。" },
    // ===== mysqli =====
    BuiltinMethod { class: "mysqli", method: "query", signature: "public function query(string $query, int $resultMode = MYSQLI_STORE_RESULT): mysqli_result|bool {}", summary: "执行 SQL 查询。" },
    BuiltinMethod { class: "mysqli", method: "prepare", signature: "public function prepare(string $query): mysqli_stmt|false {}", summary: "预处理 SQL 语句。" },
    BuiltinMethod { class: "mysqli", method: "real_escape_string", signature: "public function real_escape_string(string $string): string {}", summary: "转义字符串中的特殊字符，防 SQL 注入。" },
    BuiltinMethod { class: "mysqli", method: "begin_transaction", signature: "public function begin_transaction(int $flags = 0, ?string $name = null): bool {}", summary: "开启事务。" },
    BuiltinMethod { class: "mysqli", method: "commit", signature: "public function commit(int $flags = 0, ?string $name = null): bool {}", summary: "提交事务。" },
    BuiltinMethod { class: "mysqli", method: "rollback", signature: "public function rollback(int $flags = 0, ?string $name = null): bool {}", summary: "回滚事务。" },
    BuiltinMethod { class: "mysqli", method: "close", signature: "public function close(): bool {}", summary: "关闭数据库连接。" },
    // ===== Closure =====
    BuiltinMethod { class: "closure", method: "bind", signature: "public static function bind(Closure $closure, ?object $newThis, object|string|null $newScope = 'static'): ?Closure {}", summary: "把闭包绑定到新对象与作用域，返回新闭包。" },
    BuiltinMethod { class: "closure", method: "bindto", signature: "public function bindTo(?object $newThis, object|string|null $newScope = 'static'): ?Closure {}", summary: "把闭包绑定到新对象与作用域。" },
    BuiltinMethod { class: "closure", method: "call", signature: "public function call(object $newThis, mixed ...$args): mixed {}", summary: "临时绑定闭包并立即调用。" },
    BuiltinMethod { class: "closure", method: "fromcallable", signature: "public static function fromCallable(callable $callback): Closure|false {}", summary: "从 callable 创建闭包。" },
    // ===== Generator =====
    BuiltinMethod { class: "generator", method: "current", signature: "public function current(): mixed {}", summary: "获取生成器当前产出的值。" },
    BuiltinMethod { class: "generator", method: "key", signature: "public function key(): mixed {}", summary: "获取生成器当前产出的键。" },
    BuiltinMethod { class: "generator", method: "next", signature: "public function next(): void {}", summary: "生成器继续执行到下一个 yield。" },
    BuiltinMethod { class: "generator", method: "rewind", signature: "public function rewind(): void {}", summary: "重置生成器到第一个 yield（已开始则抛异常）。" },
    BuiltinMethod { class: "generator", method: "valid", signature: "public function valid(): bool {}", summary: "检查生成器当前迭代是否有效。" },
    BuiltinMethod { class: "generator", method: "send", signature: "public function send(mixed $value): mixed {}", summary: "向生成器发送值并恢复执行。" },
    BuiltinMethod { class: "generator", method: "getreturn", signature: "public function getReturn(): mixed {}", summary: "获取生成器 return 语句的返回值。" },
    // ===== ArrayObject =====
    BuiltinMethod { class: "arrayobject", method: "offsetget", signature: "public function offsetGet(mixed $key): mixed {}", summary: "获取指定键的值（ArrayAccess）。" },
    BuiltinMethod { class: "arrayobject", method: "offsetset", signature: "public function offsetSet(mixed $key, mixed $value): void {}", summary: "设置指定键的值（ArrayAccess）。" },
    BuiltinMethod { class: "arrayobject", method: "offsetexists", signature: "public function offsetExists(mixed $key): bool {}", summary: "检查指定键是否存在（ArrayAccess）。" },
    BuiltinMethod { class: "arrayobject", method: "offsetunset", signature: "public function offsetUnset(mixed $key): void {}", summary: "删除指定键（ArrayAccess）。" },
    BuiltinMethod { class: "arrayobject", method: "count", signature: "public function count(): int {}", summary: "获取元素个数（Countable）。" },
    BuiltinMethod { class: "arrayobject", method: "getarraycopy", signature: "public function getArrayCopy(): array {}", summary: "获取对象的数组副本。" },
    BuiltinMethod { class: "arrayobject", method: "append", signature: "public function append(mixed $value): void {}", summary: "在数组末尾追加元素。" },
    // ===== SplFileInfo =====
    BuiltinMethod { class: "splfileinfo", method: "getsize", signature: "public function getSize(): int|false {}", summary: "获取文件大小（字节）。" },
    BuiltinMethod { class: "splfileinfo", method: "getmtime", signature: "public function getMTime(): int|false {}", summary: "获取文件最后修改时间（Unix 时间戳）。" },
    BuiltinMethod { class: "splfileinfo", method: "isfile", signature: "public function isFile(): bool {}", summary: "检查是否为普通文件。" },
    BuiltinMethod { class: "splfileinfo", method: "isdir", signature: "public function isDir(): bool {}", summary: "检查是否为目录。" },
    BuiltinMethod { class: "splfileinfo", method: "getrealpath", signature: "public function getRealPath(): string|false {}", summary: "获取规范化的绝对路径。" },
    BuiltinMethod { class: "splfileinfo", method: "getpathname", signature: "public function getPathname(): string {}", summary: "获取文件路径。" },
    BuiltinMethod { class: "splfileinfo", method: "openfile", signature: "public function openFile(string $mode = 'r', bool $useIncludePath = false, ?resource $context = null): SplFileObject {}", summary: "打开文件并返回 SplFileObject。" },
    // ===== 枚举（UnitEnum / BackedEnum 接口方法，0.6.0） =====
    BuiltinMethod { class: "enum", method: "cases", signature: "public static function cases(): array {}", summary: "列出枚举的全部 case（声明顺序）。" },
    BuiltinMethod { class: "enum", method: "from", signature: "public static function from(int|string $value): static {}", summary: "从备份值创建枚举 case，值不合法时抛 ValueError（BackedEnum）。" },
    BuiltinMethod { class: "enum", method: "tryfrom", signature: "public static function tryFrom(int|string $value): ?static {}", summary: "从备份值创建枚举 case，值不合法时返回 null（BackedEnum）。" },
];

/// 类族归一：Exception / Error / Throwable 及其一切子类（RuntimeException、
/// InvalidArgumentException、PDOException、TypeError、ValueError…）共享同一组方法，
/// 凡以 exception / error 结尾（小写后）的类名都归一到 `throwable`。
fn normalize_class(class: &str) -> &str {
    if class == "throwable" || class.ends_with("exception") || class.ends_with("error") {
        return "throwable";
    }
    class
}

fn lookup(class: &str, method: &str) -> Option<&'static BuiltinMethod> {
    let class = normalize_class(class);
    let method = method.to_ascii_lowercase();
    BUILTIN_METHODS
        .iter()
        .find(|m| m.class == class && m.method == method)
}

/// 内置类方法的悬浮卡：`$e->getLine()` 悬停 `getLine`、接收者类解析为 Exception 时出卡。
///
/// `class_parents`：当前文档的类声明 (短名, 父类名列表)——用户类继承内置类
/// （`class MyEx extends Exception`）时沿父类链回溯命中内置方法。
/// `receiver_is_enum`：接收者类是 `enum` 声明时命中枚举族方法（cases/from/tryFrom）。
pub fn card_for(
    method: &str,
    preferred: Option<&str>,
    class_parents: &[(String, Vec<String>)],
    receiver_is_enum: bool,
) -> Option<String> {
    let method_lower = method.to_ascii_lowercase();
    // 0) 枚举类：UnitEnum/BackedEnum 接口方法按类族命中。
    if receiver_is_enum && let Some(m) = lookup("enum", &method_lower) {
        return Some(render(m, &display_class(preferred.unwrap_or("enum"))));
    }
    // 1) 接收者类本身就是内置类（含 Exception/Error/Throwable 族）。
    if let Some(class) = preferred {
        let short = crate::parse::receiver::short_name(class).to_ascii_lowercase();
        if let Some(m) = lookup(&short, &method_lower) {
            return Some(render(m, &display_class(class)));
        }
        // 2) 用户类继承内置类：沿父类链（最多 3 层）回溯。
        let mut frontier: Vec<String> = vec![class.to_string()];
        for _ in 0..3 {
            let mut next = Vec::new();
            for cur in &frontier {
                let cur_short = crate::parse::receiver::short_name(cur).to_ascii_lowercase();
                let Some((_, parents)) = class_parents
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(&cur_short))
                else {
                    continue;
                };
                for parent in parents {
                    let p_short = crate::parse::receiver::short_name(parent).to_ascii_lowercase();
                    if let Some(m) = lookup(&p_short, &method_lower) {
                        return Some(render(m, &display_class(parent)));
                    }
                    next.push(parent.clone());
                }
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
    }
    None
}

/// 卡片容器显示名：保留调用处写的大小写，只取短名。
fn display_class(class: &str) -> String {
    crate::parse::receiver::short_name(class).to_string()
}

fn render(m: &BuiltinMethod, class_display: &str) -> String {
    format!(
        "**`{class_display}`**\n\n```php\n<?php\n{}\n```\n\n---\n\n{}\n\n*PHP 内置方法*",
        m.signature, m.summary
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exception_family_getline_and_getfile() {
        for class in [
            "Exception",
            "Error",
            "Throwable",
            "\\Exception",
            "RuntimeException",
            "InvalidArgumentException",
            "PDOException",
            "JsonException",
            "TypeError",
            "ValueError",
        ] {
            let card = card_for("getLine", Some(class), &[], false).unwrap_or_else(|| panic!("{class}::getLine 应出卡"));
            assert!(card.contains("获取异常被抛出的行号"), "{card}");
            assert!(card.contains("PHP 内置方法"), "{card}");
        }
        let card = card_for("getFile", Some("Exception"), &[], false).unwrap();
        assert!(card.contains("获取异常被抛出所在的文件"), "{card}");
    }

    #[test]
    fn datetime_pdo_closure_generator_methods() {
        assert!(card_for("format", Some("DateTime"), &[], false).unwrap().contains("格式化日期时间"));
        assert!(card_for("format", Some("DateTimeImmutable"), &[], false).is_some());
        assert!(card_for("prepare", Some("PDO"), &[], false).unwrap().contains("预处理 SQL"));
        assert!(card_for("fetchAll", Some("PDOStatement"), &[], false).is_some());
        assert!(card_for("real_escape_string", Some("mysqli"), &[], false).is_some());
        assert!(card_for("bindTo", Some("Closure"), &[], false).is_some());
        assert!(card_for("send", Some("Generator"), &[], false).is_some());
    }

    #[test]
    fn user_class_extends_exception_hits_builtin_table() {
        let parents = vec![("MyException".to_string(), vec!["Exception".to_string()])];
        let card = card_for("getLine", Some("MyException"), &parents, false).expect("子类应经父类链命中内置方法");
        assert!(card.contains("Exception"), "容器应显示内置父类：{}", card);
        // 深层继承：RuntimeException 也属 exception 族（名字后缀归一）
        let deep = vec![
            ("SubEx".to_string(), vec!["MidEx".to_string()]),
            ("MidEx".to_string(), vec!["RuntimeException".to_string()]),
        ];
        let card = card_for("getLine", Some("SubEx"), &deep, false).expect("RuntimeException 族应命中");
        assert!(card.contains("RuntimeException"), "{}", card);
        // 与内置类无关的用户类不出卡
        assert!(card_for("getLine", Some("UserService"), &[], false).is_none());
    }

    #[test]
    fn unknown_method_or_class_is_none() {
        assert!(card_for("noSuchMethod", Some("Exception"), &[], false).is_none());
        assert!(card_for("getLine", Some("UserService"), &[], false).is_none());
        assert!(card_for("getLine", None, &[], false).is_none());
    }
}
