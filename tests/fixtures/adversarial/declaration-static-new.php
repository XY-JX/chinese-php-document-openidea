<?php
// expect-code-actions: 0
// expect-diagnostics: 0
// 审核 0.5.10 夹具：声明、parent:: 静态调用、构造调用都不是全局调用。
class B extends A {
    function mbereg($p) {}
    public function f($p) {
        parent::mbereg($p);
        self::mbereg($p);
        static::mbereg($p);
        new mbereg($p);
        Foo\mbereg($p);
        Foo\Bar\mbereg($p);
    }
}
function each($x) {}
parent::each($x);
