<?php
// expect-code-actions: 2
// expect-diagnostics: 3
// 正例对照：裸全局调用与前导 \ 全限定全局各一处改名；mbereg×2 与 each×1 三处弃用告警（均为裸/全限定全局调用）。
mbereg($p, $s);
\mbereg($p, $s);
each($x);
