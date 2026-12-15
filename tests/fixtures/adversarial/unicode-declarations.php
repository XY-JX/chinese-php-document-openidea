<?php
// expect-code-actions: 0
// expect-diagnostics: 0
// 审核 0.5.8 夹具：多字节名字的定义行含 trim( 调用——切片不得 panic、不算 trim 定义。
function 中文名() {
    return trim($x);
}
$y = 中文名($z);
