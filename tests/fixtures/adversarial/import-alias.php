<?php
// expect-code-actions: 0
// expect-diagnostics: 0
// 导入别名调用不是全局内置（use function/const 的别名登记）。
use function Vendor\Lib\tool as mbereg;
use const Vendor\FLAG as each;
mbereg($p);
