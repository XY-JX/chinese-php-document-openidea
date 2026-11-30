import assert from 'node:assert/strict';
import test from 'node:test';
import { buildIndex, extractFunctions, rustTable, toMarkdown } from '../scripts/documents.mjs';

test('生成 Rust 原始字符串时不能被文档内容提前闭合', () => {
  const source = rustTable(buildIndex([{ name: 'test_fn', markdown: '中文 "## 引号', source: 'a.php' }]));
  assert.match(source, /pub\(crate\) static DOCUMENTS/);
  assert.ok(source.includes('r###"中文 "## 引号"###'));
});

test('提取顶层 PHP 函数的中文注释与签名', () => {
  const rows = extractFunctions('<?php /** 获取字符串长度 */ function strlen($s) {}', 'standard.php');
  assert.equal(rows.length, 1);
  assert.equal(rows[0].name, 'strlen');
  assert.match(rows[0].markdown, /获取字符串长度/);
  assert.match(rows[0].markdown, /function strlen\(\$s\)/);
  assert.equal(rows[0].source, 'standard.php');
});

test('跳过类方法、命名空间函数及没有注释的函数', () => {
  assert.deepEqual(extractFunctions('<?php class A { /** 中文 */ function strlen() {} }', 'a.php'), []);
  assert.deepEqual(extractFunctions('<?php namespace Other; /** 中文 */ function strlen() {}', 'a.php'), []);
  assert.deepEqual(extractFunctions('<?php function undocumented() {}', 'a.php'), []);
});

test('允许没有名称的全局 namespace 包裹，拒绝命名 namespace', () => {
  const source = '<?php namespace { /** 中文说明 */ function strlen($s) {} }';
  assert.equal(extractFunctions(source, 'a.php')[0].name, 'strlen');
});

test('保留中文、实体、段落和 PHP 示例', () => {
  const html = '<h3>说明</h3><p>长度 &amp; 字符</p><pre><code>&lt;?php echo strlen("中文");</code></pre>';
  const result = toMarkdown(html);
  assert.match(result, /说明/);
  assert.match(result, /长度 & 字符/);
  assert.match(result, /<\?php echo strlen/);
  assert.match(result, /```/);
});

test('上游 phpcode 高亮 div 转成带换行的安全代码围栏', () => {
  const html = '<div class="phpcode"><span>&lt;?php<br>echo strlen("中文");</span></div>';
  const result = toMarkdown(html);
  assert.match(result, /```php\n<\?php\necho strlen/);
});

test('去掉脚本、样式、图片、iframe 和事件属性', () => {
  const result = toMarkdown('<script>bad()</script><style>body{}</style><img src="x"><iframe>secret</iframe><p onclick="bad()">说明</p>');
  assert.match(result, /说明/);
  assert.doesNotMatch(result, /bad|body|secret|onclick|!\[/);
});

test('链接仅允许 HTTPS 官方 PHP 手册且不允许凭据', () => {
  const result = toMarkdown('<a href="javascript:alert(1)">危险</a> <a href="https://evil.invalid/a">外部</a> <a href="https://u:p@www.php.net/a">凭据</a> <a href="https://www.php.net/manual/zh/function.strlen.php">手册</a>');
  assert.doesNotMatch(result, /javascript|evil\.invalid|u:p/);
  assert.match(result, /\[手册\]\(https:\/\/www.php.net\/manual\/zh\/function.strlen.php\)/);
});

test('文本中伪造的 Markdown/HTML 不成为可执行标记或远端图片', () => {
  const result = toMarkdown('<p>&lt;script&gt;bad()&lt;/script&gt; ![x](https://evil.invalid/x)</p>');
  assert.doesNotMatch(result, /<script>/);
  assert.ok(result.includes(String.raw`\!\[`));
});

test('相同输入产生稳定排序且名称大小写不敏感的索引', () => {
  const rows = [
    { name: 'Zed', markdown: '中文乙', source: 'b.php' },
    { name: 'Alpha', markdown: '中文甲', source: 'a.php' },
  ];
  assert.deepEqual(Object.keys(buildIndex(rows)), ['alpha', 'zed']);
  assert.equal(JSON.stringify(buildIndex(rows)), JSON.stringify(buildIndex([...rows].reverse())));
});

test('拒绝重复函数名及不安全的索引名称', () => {
  const row = { name: 'strlen', markdown: '中文', source: 'a.php' };
  assert.throws(() => buildIndex([row, { ...row, name: 'STRLEN' }]), /重复/);
  assert.throws(() => buildIndex([{ ...row, name: '__proto__' }]), /名称/);
});

test('不会把纯英文注释当作中文文档', () => {
  assert.deepEqual(extractFunctions('<?php /** Return the length. */ function strlen($s) {}', 'a.php'), []);
});

test('处理多行 PHPDoc 并避免签名代码围栏被注释截断', () => {
  const source = '<?php\n/**\n * <p>获取字符串长度</p>\n * @return int\n */\nfunction strlen ($s) {}';
  const row = extractFunctions(source, 'a.php')[0];
  assert.match(row.markdown, /获取字符串长度/);
  assert.doesNotMatch(row.markdown, /\* <p>/);
});
