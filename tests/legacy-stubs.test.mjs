import assert from 'node:assert/strict';
import test from 'node:test';
import { execFileSync } from 'node:child_process';
import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { normalizeLegacyStub } from '../scripts/legacy-stubs.mjs';
import { extractFunctions } from '../scripts/documents.mjs';

// 复现固定上游 Reflection.php 的注释损坏结构，不执行其中的 PHP。
const broken = `<?php
class ReflectionExtension {
    /**
     * Gets extension functions
     * @link http://php.net/manual/en/reflectionextension.getfunctions.php
/**
*<div id="function.defined">检查常量是否存在</div>
         * @return ReflectionFunction[] An associative array of <b>ReflectionFunction</b> objects,*/
     * for each function defined in the extension with the keys being the function
     * names. If no function are defined, an empty array is returned.
     * @since 5.0
     */
    public function getFunctions () {}
}
/** 获取字符串长度 */
function strlen($text) {}
`;

test('重现原始存根的非法注释，并修补后保留顶层函数', () => {
  assert.throws(() => extractFunctions(broken, 'Reflection/Reflection.php'), /unexpected '\*'/);
  const fixed = normalizeLegacyStub(broken, 'Reflection/Reflection.php');
  const entries = extractFunctions(fixed, 'Reflection/Reflection.php');
  assert.deepEqual(entries.map(row => row.name), ['strlen']);
});

test('修补保持字符位置、行号、声明和中文内容', () => {
  const fixed = normalizeLegacyStub(broken, 'Reflection/Reflection.php');
  assert.equal(fixed.length, broken.length);
  assert.equal(fixed.split('\n').length, broken.split('\n').length);
  assert.ok(fixed.includes('检查常量是否存在'));
  assert.ok(fixed.includes('public function getFunctions () {}'));
});

test('已修补文本幂等，CRLF 格式同样可解析', () => {
  const source = broken.replaceAll('\n', '\r\n');
  const fixed = normalizeLegacyStub(source, 'Reflection/Reflection.php');
  assert.equal(normalizeLegacyStub(fixed, 'Reflection/Reflection.php'), fixed);
  assert.equal(extractFunctions(fixed, 'Reflection/Reflection.php').length, 1);
});

test('构建入口应用定点修补，并将处理记录写入覆盖率报告', async t => {
  const directory = await mkdtemp(path.join(tmpdir(), 'php-doc-build-test-'));
  t.after(() => rm(directory, { recursive: true, force: true }));
  await mkdir(path.join(directory, 'Reflection'));
  await writeFile(path.join(directory, 'Reflection', 'Reflection.php'), broken);
  const functions = ['strpos', 'array_map', 'json_encode', 'mb_strlen']
    .map(name => `/** 中文测试文档 */ function ${name}($value) {}`).join('\n');
  await writeFile(path.join(directory, 'functions.php'), '<?php\n' + functions);
  const out = path.join(directory, 'generated');
  const script = fileURLToPath(new URL('../scripts/build-docs.mjs', import.meta.url));
  execFileSync(process.execPath, [script, '--source', directory, '--out', out], {
    cwd: fileURLToPath(new URL('../', import.meta.url)), encoding: 'utf8',
  });
  const report = JSON.parse(await readFile(path.join(out, 'coverage.json'), 'utf8'));
  assert.equal(report.functions, 5);
  assert.deepEqual(report.normalizedFiles, ['Reflection/Reflection.php']);
});

test('不改变其他文件，也不静默接受未识别的损坏模式', () => {
  assert.equal(normalizeLegacyStub(broken, 'Other/Other.php'), broken);
  const unknown = broken.replace('ReflectionFunction[]', 'DifferentType[]');
  assert.throws(() => normalizeLegacyStub(unknown, 'Reflection/Reflection.php'), /修补边界/);
});
