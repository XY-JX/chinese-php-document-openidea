import assert from 'node:assert/strict';
import test from 'node:test';
import { extractFunctions, preferChineseLayout } from '../scripts/documents.mjs';

const doc = (comment, name = 'strlen') =>
  extractFunctions(`<?php /** ${comment} */ function ${name}($s) {}`, 'a.php')[0]?.markdown;

test('有汉化标题时标题置顶，签名随后', () => {
  const html = '<div id="function.strlen"><h1 class="refname">strlen</h1><p class="verinfo">(PHP 4, PHP 5, PHP 7)</p>'
    + '<p class="refpurpose"><span class="refname">strlen</span> &mdash; <span class="dc-title">取得字符串长度</span></p>'
    + '<h3 class="title">说明</h3><p class="para">返回字符串长度。</p></div>';
  const markdown = doc(html);
  const title = markdown.indexOf('**取得字符串长度**');
  const fence = markdown.indexOf('```php');
  assert.ok(title >= 0 && fence > title, '中文标题必须排在签名之前');
  assert.ok(markdown.indexOf('返回字符串长度。') > fence);
});

test('英文身份信息沉底为页脚，不再占据顶部', () => {
  const html = '<h1 class="refname">strlen</h1><p class="verinfo">(PHP 4, PHP 5, PHP 7)</p>'
    + '<p class="refpurpose"><span class="refname">strlen</span> &mdash; <span class="dc-title">取得字符串长度</span></p>'
    + '<h3 class="title">说明</h3><p class="para">返回字符串长度。</p>'
    + '@return int the length';
  const markdown = doc(html);
  assert.doesNotMatch(markdown, /^# strlen/m);
  assert.doesNotMatch(markdown, /^\(PHP 4, PHP 5, PHP 7\)$/m);
  const footer = markdown.slice(markdown.indexOf('\n---\n'));
  assert.match(footer, /`strlen`/);
  assert.match(footer, /\(PHP 4, PHP 5, PHP 7\)/);
  assert.match(footer, /@return int the length/);
  assert.ok(footer.indexOf('@return') > footer.indexOf('---'));
});

test('界面文案标签汉化：Example 与 Note', () => {
  const html = '<h3 class="title">范例</h3>'
    + '<p><strong>Example #1 <span class="function"><strong>strlen()</strong></span> 例子</strong></p>'
    + '<div class="phpcode"><span>&lt;?php<br>echo strlen("a");</span></div>'
    + '<h3 class="title">注释</h3><blockquote><p><strong>Note</strong>: 此函数安全。</p></blockquote>';
  const markdown = doc(html);
  assert.match(markdown, /范例 #1/);
  assert.doesNotMatch(markdown, /Example #/);
  assert.match(markdown, /\*\*注意\*\*：/);
  assert.doesNotMatch(markdown, /\*\*Note\*\*/);
});

test('未汉化标题不提升，正文保持原序', () => {
  const layout = preferChineseLayout('strlen', 'strlen — Returns the length\n\n### 说明\n\nSome text.');
  assert.equal(layout.title, null);
  assert.match(layout.body, /^strlen — Returns the length/);
});

test('纯中文注释无标题时正文原样保留', () => {
  const markdown = doc('获取字符串长度');
  assert.match(markdown, /获取字符串长度/);
  assert.match(markdown, /function strlen/);
  assert.doesNotMatch(markdown, /\n---\n/);
});

test('类别脚注丢弃且不误删普通短正文', () => {
  const layout = preferChineseLayout('json_encode', '### 说明\n\n编码。\n\nJSON 函数');
  assert.equal(layout.body, '### 说明\n\n编码。');
  const short = preferChineseLayout('strlen', 'strlen 函数');
  assert.equal(short.body, 'strlen 函数');
});
