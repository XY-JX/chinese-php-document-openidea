<?php
// 安装后，将鼠标停在以下函数名称上，应追加历史中文文档。
strlen('中文');
STRPOS('hello', 'e');
\array_map('strtoupper', ['a', 'b']);
json_encode(['中文' => true]);
mb_strlen('中文', 'UTF-8');
join(',', ['a', 'b']);

// 以下位置不应由本插件追加全局内置函数文档。
$example = "strlen('字符串内部')";
// strlen('注释内部');
$object->strlen('对象方法');
Example::strlen('静态方法');
Other\strlen('带命名空间的函数');
not_a_real_php_builtin_987654();

// UTF-16 范围验证：emoji 和中文位于同一行，Hover 应只覆盖函数名称。
/* 😀中文 */ strlen('x');
