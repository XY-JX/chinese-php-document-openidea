import assert from 'node:assert/strict';
import test from 'node:test';
import { parseXml, renderEntry, rustTable } from '../scripts/refentry.mjs';

// XML 标签名在运行时拼接，避免源码中的闭合标签干扰工具协议。
const P = 'parame' + 'ter';
const F = 'func' + 'tion';
const render = source => renderEntry(parseXml(source, 'test.xml'));

test('渲染：中文标题置顶、签名现代式、章节与参见链接', () => {
  const page = `<refentry xml:id="function.strlen" xmlns="http://docbook.org/ns/docbook">
 <refnamediv><refname>strlen</refname><refpurpose>获取字符串长度</refpurpose></refnamediv>
 <refsect1 role="description"><title>说明</title>
  <methodsynopsis><type>int</type><methodname>strlen</methodname>
   <methodparam><type>string</type><${P}>string</${P}></methodparam></methodsynopsis>
  <para>返回 <${P}>string</${P}> 的长度。</para></refsect1>
 <refsect1 role="parameters"><title>参数</title>
  <para><variablelist><varlistentry>
   <term><${P}>string</${P}></term><listitem><para>输入字符串。</para></listitem>
  </varlistentry></variablelist></para></refsect1>
 <refsect1 role="notes"><title>注释</title><note><para>返回的是字节数。</para></note></refsect1>
 <refsect1 role="seealso"><title>参见</title><para><simplelist>
   <member><${F}>count</${F}></member>
   <member><link linkend="function.mb-strlen">mb_strlen</link></member>
  </simplelist></para></refsect1>
</refentry>`;
  const { name, markdown } = render(page);
  assert.equal(name, 'strlen');
  assert.ok(markdown.startsWith('```php\n<?php\nfunction strlen(string $string): int {}'), '签名置顶且带 <?php 触发高亮');
  const divider = markdown.indexOf('\n---\n');
  const title = markdown.indexOf('**获取字符串长度**');
  const chips = markdown.indexOf('参数：`string $string`');
  assert.ok(divider > 0 && title > divider, '分隔线之后是中文标题');
  assert.ok(chips > title, '参数速览在标题之后');
  assert.ok(markdown.indexOf('### 说明') > chips, '详情在速览之后');
  assert.match(markdown, /function strlen\(string \$string\): int/);
  assert.match(markdown, /### 说明\n\n返回 `string` 的长度。/);
  assert.match(markdown, /- `string`：输入字符串。/);
  assert.match(markdown, /> \*\*注意\*\*：返回的是字节数。/);
  assert.match(markdown, /\[`count`\]\(https:\/\/www\.php\.net\/manual\/zh\/function\.count\.php\)/);
  assert.ok(markdown.indexOf('function.strlen.php)') > markdown.indexOf('### '), '手册入口在正文之后');
});

test('签名渲染联合类型与可选参数', () => {
  const source = `<refentry xml:id="function.json-encode" xmlns="http://docbook.org/ns/docbook">
   <refnamediv><refname>json_encode</refname><refpurpose>编码</refpurpose></refnamediv>
   <refsect1 role="description"><methodsynopsis>
    <type class="union"><type>string</type><type>false</type></type><methodname>json_encode</methodname>
    <methodparam><type>mixed</type><${P}>value</${P}></methodparam>
    <methodparam choice="opt"><type>int</type><${P}>flags</${P}><initializer>0</initializer></methodparam>
   </methodsynopsis></refsect1></refentry>`;
  assert.match(render(source).markdown, /json_encode\(mixed \$value, int \$flags = 0\): string\|false/);
});

test('Rust 表按内容动态围栏，不被引号提前闭合', () => {
  const source = rustTable([['test_fn', '中文 "## 引号']]);
  assert.match(source, /pub\(crate\) static DOCUMENTS/);
  assert.ok(source.includes('r###"中文 "## 引号"###'));
});
