import assert from 'node:assert/strict';
import test from 'node:test';
import { buildIndex } from '../scripts/documents.mjs';

const known = [
  ['cli_get_process_title', ['standard/basic.php', 'standard/standard_9.php']],
  ['cli_set_process_title', ['standard/basic.php', 'standard/standard_9.php']],
  ['is_iterable', ['Core/Core.php', 'SPL/SPL.php']],
  ['socket_import_stream', ['sockets/sockets.php', 'standard/standard_8.php']],
  ['strtr', ['standard/_standard_manual.php', 'standard/standard_1.php']],
  ['cubrid_execute', ['cubrid/cubrid.php', 'cubrid/cubrid.php']],
  ['session_set_save_handler', ['session/session.php', 'session/session.php']],
  ['stream_context_set_option', ['standard/standard_6.php', 'standard/standard_6.php']],
];
function rows(name, sources) {
  return sources.map((source, i) => ({
    name,
    source,
    markdown: `\`\`\`php\nfunction ${name}($variant${i})\n\`\`\`\n\n中文说明${i}`,
  }));
}

for (const [name, sources] of known) {
  test(`已核实的 ${name} 保留全部历史签名、正文及来源`, () => {
    const report = [];
    const index = buildIndex(rows(name, sources), { onDuplicate: item => report.push(item) });
    assert.match(index[name].markdown, /\$variant0/);
    assert.match(index[name].markdown, /\$variant1/);
    assert.match(index[name].markdown, /中文说明0/);
    assert.match(index[name].markdown, /中文说明1/);
    assert.deepEqual(index[name].sources, [...new Set(sources)].sort());
    assert.equal(index[name].variants, 2);
    assert.deepEqual(report, [{ name, sources: [...new Set(sources)].sort(), variants: 2 }]);
  });
}

test('已登记函数但来源或出现次数异常时仍拒绝，不静默覆盖', () => {
  const [name, sources] = known[0];
  const good = rows(name, sources);
  assert.throws(() => buildIndex([good[0], { ...good[1], source: 'unexpected.php' }]), /重复.*来源|来源.*重复/);
  assert.throws(() => buildIndex([...good, good[0]]), /重复.*来源|来源.*重复/);
  assert.throws(() => buildIndex([good[0], good[0]]), /重复.*来源|来源.*重复/);
});

test('未登记重复名即使正文相同也保持严格报错', () => {
  const row = { name: 'unknown_duplicate', markdown: '中文说明', source: 'a.php' };
  assert.throws(() => buildIndex([row, row]), /重复/);
});

test('重复变体的合并结果不依赖输入顺序，名称匹配不区分大小写', () => {
  const [name, sources] = known[0];
  const input = rows(name, sources);
  input[1].name = name.toUpperCase();
  assert.equal(JSON.stringify(buildIndex(input)), JSON.stringify(buildIndex([...input].reverse())));
});

test('完全相同的已登记正文只显示一次，但仍记录两个原始变体', () => {
  const [name, sources] = known[0];
  const input = rows(name, sources).map(row => ({ ...row, markdown: '完全相同的中文说明' }));
  const item = buildIndex(input)[name];
  assert.equal((item.markdown.match(/完全相同的中文说明/g) ?? []).length, 1);
  assert.equal(item.variants, 2);
});
