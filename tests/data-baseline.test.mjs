import assert from 'node:assert/strict';
import test from 'node:test';
import { checkBaseline } from '../scripts/baseline.mjs';

const baseline = { builtinNames: 3503, functions: 1550, constantsTotal: 6007 };

test('条目基线护栏放行增长与小幅波动', () => {
  assert.deepEqual(checkBaseline({ builtinNames: 3510, functions: 1560, constantsTotal: 6100 }, baseline), []);
  // −6% 在容忍度内（上游小幅整理）
  assert.deepEqual(checkBaseline({ builtinNames: 3300, functions: 1500, constantsTotal: 6000 }, baseline), []);
});

test('条目基线护栏拦住骤降（迁移兜底失效的样子）', () => {
  // 复刻迁移期实测：条目从 3505 掉到 2074（−41%）、译文 1552→1251（−19%）都必须被拦
  const problems = checkBaseline({ builtinNames: 2074, functions: 1251, constantsTotal: 6007 }, baseline);
  assert.equal(problems.length, 2);
  assert.match(problems[0], /函数条目 3503 → 2074/);
  assert.match(problems[0], /40\.8%/);
  assert.match(problems[1], /中文译文 1550 → 1251/);
});

test('基线缺字段或为零时不误拦', () => {
  assert.deepEqual(checkBaseline({ builtinNames: 10 }, { builtinNames: 0 }), []);
  assert.deepEqual(checkBaseline({ builtinNames: 10 }, {}), []);
});
