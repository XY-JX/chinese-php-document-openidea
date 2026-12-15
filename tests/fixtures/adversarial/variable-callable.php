<?php
// expect-code-actions: 0
// expect-diagnostics: 0
// 审核 0.5.12 复测夹具：变量可调用不是全局内置，不得改名。
$mbereg = fn($value) => $value;
$mbereg('value');
