import assert from 'node:assert/strict';
import test from 'node:test';
import { collectEntities, expandEntities } from '../scripts/entities.mjs';

test('实体合并 zh 优先，doc-en 仅回退；支持两种定义风格', () => {
  const map = collectEntities(
    [`<!ENTITY reftitle.notes '<title>注释</title>'>`],
    [`<entities><entity name="string"><type>string</type></entity><entity name="reftitle.notes"><title>Notes</title></entity></entities>`],
  );
  assert.equal(map.get('reftitle.notes'), '<title>注释</title>');
  assert.match(map.get('string'), /<type>string<\/type>/);
});

test('实体展开跳过 CDATA，递归展开，未定义引用报错', () => {
  const map = collectEntities([`<!ENTITY a 'A&b;'><!ENTITY b 'B'>`], []);
  assert.equal(expandEntities('x&a;y', map), 'xABy');
  assert.equal(expandEntities('<![CDATA[&a;]]>', map), '<![CDATA[&a;]]>');
  assert.throws(() => expandEntities('&missing;', map), /未定义/);
  assert.equal(expandEntities('&missing;', map, { onMissing: n => `[${n}]` }), '[missing]');
  assert.equal(expandEntities('&nbsp;&excl;', map), ' !');
});
