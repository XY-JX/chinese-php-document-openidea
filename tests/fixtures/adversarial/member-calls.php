<?php
// expect-code-actions: 0
// expect-diagnostics: 0
// 审核 0.5.9 夹具：方法/静态调用与全局函数同名不算全局调用。
$query->join('users', 'users.id', '=', 'posts.user_id');
$collection->each($x);
Foo::mbereg($p);
$obj?->mbereg($p);
