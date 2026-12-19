// 英文兑底卡混入 doc-zh 共享中译实体：句式实体、URL 排除、共享页 include 中译版。
import assert from 'node:assert/strict';
import test from 'node:test';
import { collectEntities, collectZhOverrides, expandEntities, makeOnMissing, overlayEntities } from '../scripts/entities.mjs';
import { parseXml, renderEntry } from '../scripts/refentry.mjs';

// XML 标签名在运行时拼接，避免源码中的闭合标签干扰工具协议（与 refentry.test.mjs 同一做法）。
const P = 'parame' + 'ter';

test('中译实体被拼入英文卡：句式实体与栏目标题按官网行为混入', () => {
  const zhTexts = [`
    <!ENTITY reftitle.description '<title>说明</title>'>
    <!ENTITY return.falseforfailure ' 或者在失败时返回 &false;'>
    <!ENTITY false '<constant>false</constant>'>
  `];
  const enMap = collectEntities([`
    <entities>
      <entity name="reftitle.description"><title>Description</title></entity>
      <entity name="return.falseforfailure"> or &false; on failure</entity>
      <entity name="false"><constant>false</constant></entity>
    </entities>
  `], []);
  const mixed = overlayEntities(enMap, collectZhOverrides(zhTexts));
  const page = `<refentry xml:id="function.demo_fn" xmlns="http://docbook.org/ns/docbook">
 <refnamediv><refname>demo_fn</refname><refpurpose>Demo function</refpurpose></refnamediv>
 <refsect1 role="description"> &reftitle.description;
  <para>Result &return.falseforfailure;.</para></refsect1>
</refentry>`;
  const card = renderEntry(parseXml(expandEntities(page, mixed), 'test.xml'), { language: 'en' });
  assert.match(card.markdown, /### 说明/, '栏目标题实体混入中译');
  assert.match(card.markdown, /或者在失败时返回/, '句式实体混入中译');
  assert.ok(!card.markdown.includes('on failure'), '英文句式值已被中译覆盖');
  assert.match(card.markdown, /`false`/, '中译值里引用的非中译实体仍按英文表展开');
  assert.deepEqual([...mixed.hits.keys()].sort(), ['reftitle.description', 'return.falseforfailure'], '命中计数记入 hits');
});

test('URL 实体不被中译：url./link 类名称与 URL 值排除在覆盖表外', () => {
  const zhTexts = [`
    <!ENTITY url.download 'https://www.php.net/downloads.zh.php'>
    <!ENTITY link.homepage '参见 https://www.php.net/ 中文说明'>
    <!ENTITY note.sneaky 'https://example.com/中文路径'>
    <!ENTITY note.ok '此函数可安全用于二进制对象。'>
  `];
  const overrides = collectZhOverrides(zhTexts);
  assert.ok(overrides.has('note.ok'));
  assert.ok(!overrides.has('url.download'), '值是 URL 不进覆盖表');
  assert.ok(!overrides.has('link.homepage'), '实体名属 link 类不进覆盖表');
  assert.ok(!overrides.has('note.sneaky'), '值以 https 开头不进覆盖表');
  const enMap = collectEntities([`
    <entities>
      <entity name="url.download">https://www.php.net/downloads</entity>
      <entity name="link.homepage">See the homepage</entity>
      <entity name="note.sneaky">https://example.com/en-path</entity>
      <entity name="note.ok">This function is binary-safe.</entity>
    </entities>
  `], []);
  const mixed = overlayEntities(enMap, overrides);
  const page = `<refentry xml:id="function.demo_fn" xmlns="http://docbook.org/ns/docbook">
 <refnamediv><refname>demo_fn</refname><refpurpose>Demo</refpurpose></refnamediv>
 <refsect1 role="notes"><note>
  <para>&link.homepage; &note.sneaky; &note.ok;</para>
 </note></refsect1>
</refentry>`;
  const card = renderEntry(parseXml(expandEntities(page, mixed), 'test.xml'), { language: 'en' });
  assert.match(card.markdown, /See the homepage/, 'URL 类实体保留英文原值');
  assert.ok(!card.markdown.includes('参见'), 'link 类实体未被中译');
  assert.ok(!card.markdown.includes('中文路径'), 'URL 值未被中译');
  assert.match(card.markdown, /此函数可安全用于二进制对象/, '普通句式实体照常中译');
});

test('include 文件用中译版：共享页 include 读 doc-zh 同名含 CJK 文件', () => {
  const store = new Map([
    ['/en/reference/strings/charsets.xml', '<?xml version="1.0"?><!-- en --><table>Supported charsets</table>'],
    ['/zh/reference/strings/charsets.xml', '<table><title>支持的字符集</title></table>'],
    ['/en/reference/strings/other.xml', '<para>English note</para>'],
    ['/zh/reference/strings/other.xml', '<para>English note too</para>'],
  ]);
  const zhIncludeHits = new Map();
  const { includeFiles, onMissing } = makeOnMissing({
    read: filename => store.get(filename),
    zhIncludes: new Map([
      ['reference.strings.charsets', '/zh/reference/strings/charsets.xml'],
      ['reference.strings.other', '/zh/reference/strings/other.xml'],
    ]),
    zhHits: zhIncludeHits,
  });
  includeFiles.set('reference.strings.charsets', '/en/reference/strings/charsets.xml');
  includeFiles.set('reference.strings.other', '/en/reference/strings/other.xml');

  const zh = onMissing('reference.strings.charsets');
  assert.match(zh, /支持的字符集/, '含 CJK 的 doc-zh 同名文件替代英文版');
  assert.ok(!zh.includes('Supported charsets'));
  assert.ok(!zh.includes('<?xml') && !zh.includes('<!--'), '原有清理：去 XML 声明与注释');

  const en = onMissing('reference.strings.other');
  assert.match(en, /English note/, 'zh 同名文件无 CJK 时保留英文版');
  assert.ok(!zhIncludeHits.has('reference.strings.other'));
  assert.equal(zhIncludeHits.get('reference.strings.charsets'), 1);

  const mixed = overlayEntities(collectEntities([''], []), collectZhOverrides(['']));
  const page = `<refentry xml:id="function.demo_fn" xmlns="http://docbook.org/ns/docbook">
 <refnamediv><refname>demo_fn</refname><refpurpose>Demo</refpurpose></refnamediv>
 <refsect1 role="parameters"><variablelist><varlistentry>
  <term><${P}>encoding</${P}></term><listitem><para>&reference.strings.charsets;</para></listitem>
 </varlistentry></variablelist></refsect1>
</refentry>`;
  const card = renderEntry(parseXml(expandEntities(page, mixed, { onMissing }), 'test.xml'), { language: 'en' });
  assert.match(card.markdown, /支持的字符集/, '中译共享页拼进英文卡');
  assert.ok(!card.markdown.includes('Supported charsets'));
});
