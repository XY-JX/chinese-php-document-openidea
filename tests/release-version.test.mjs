import assert from 'node:assert/strict';
import test from 'node:test';
import { spawnSync } from 'node:child_process';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { validateReleaseVersion } from '../scripts/release-version.mjs';

function metadata(version = '0.1.0') {
  return {
    pluginToml: `id = "local.chinese-php-document"\nversion = "${version}"\n[[contributes.providers]]\nkinds = ["hover"]\n`,
    cargoToml: `[package]\nname = "chinese-php-document"\nversion = "${version}"\n[dependencies]\nother = "1"\n`,
    packageJson: JSON.stringify({ name: 'test', version }),
    cargoLock: `# generated\nversion = 4\n\n[[package]]\nname = "chinese-php-document"\nversion = "${version}"\ndependencies = []\n`,
  };
}

test('正式版本 tag 必须与三个版本源一致', () => {
  assert.equal(validateReleaseVersion({ ...metadata(), tag: 'v0.1.0' }), '0.1.0');
  assert.equal(validateReleaseVersion({ ...metadata('12.30.4'), tag: 'v12.30.4' }), '12.30.4');
});

test('手动构建可以不提供 tag', () => {
  assert.equal(validateReleaseVersion(metadata()), '0.1.0');
});

test('拒绝不匹配或非正式版本 tag', () => {
  for (const tag of ['v0.1.1', '0.1.0', 'v01.1.0', 'v0.1.0-beta', 'v0.1.0; echo bad', 'v0.1.0\n']) {
    assert.throws(() => validateReleaseVersion({ ...metadata(), tag }), /tag|版本/);
  }
});

test('拒绝版本源不一致、缺失、重复或前导零', () => {
  const input = metadata();
  assert.throws(() => validateReleaseVersion({ ...input, pluginToml: 'id = "x"' }), /version/);
  assert.throws(() => validateReleaseVersion({ ...input, cargoToml: '[package]\nversion="0.1.1"' }), /不一致/);
  assert.throws(() => validateReleaseVersion({ ...input, pluginToml: 'version="0.1.0"\nversion="0.1.0"' }), /重复/);
  assert.throws(() => validateReleaseVersion({ ...input, packageJson: '{"version":"0.1.0","version":"0.1.0"}' }), /重复/);
  assert.throws(() => validateReleaseVersion(metadata('01.1.0')), /正式版本/);
  assert.throws(() => validateReleaseVersion({ ...input, packageJson: '{"name":"x"}' }), /version/);
});

test('拒绝 Cargo.lock 根包版本不同步或缺失（防 --locked 构建失败）', () => {
  const input = metadata();
  assert.throws(() => validateReleaseVersion({
    ...input, cargoLock: '[[package]]\nname = "chinese-php-document"\nversion = "0.0.9"\n',
  }), /不一致/);
  assert.throws(() => validateReleaseVersion({ ...input, cargoLock: 'version = 4\n' }), /Cargo\.lock/);
  assert.throws(() => validateReleaseVersion({
    ...input, cargoLock: '[[package]]\nname = "chinese-php-document"\nversion = "0.1.0"\nsource = "registry+x"\n',
  }), /Cargo\.lock/);
});

test('只读取指定 TOML 层级及 JSON 根版本', () => {
  const input = metadata();
  assert.equal(validateReleaseVersion({
    ...input,
    pluginToml: 'version = "0.1.0" # 版本\n[other]\nversion="9.0.0"',
    cargoToml: '[package]\nversion=\'0.1.0\'\n[dependencies]\nversion="9.0.0"',
    packageJson: '{"version":"0.1.0","metadata":{"version":"9.0.0"}}',
  }), '0.1.0');
});

async function fixture(t) {
  const directory = await mkdtemp(path.join(tmpdir(), 'php-doc-version-test-'));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const input = metadata();
  await writeFile(path.join(directory, 'plugin.toml'), input.pluginToml);
  await writeFile(path.join(directory, 'Cargo.toml'), input.cargoToml);
  await writeFile(path.join(directory, 'package.json'), input.packageJson);
  await writeFile(path.join(directory, 'Cargo.lock'), input.cargoLock);
  return directory;
}
const script = fileURLToPath(new URL('../scripts/release-version.mjs', import.meta.url));

test('CLI 在 tag 校验成功后才写入 GITHUB_OUTPUT', async t => {
  const directory = await fixture(t);
  const output = path.join(directory, 'output.txt');
  const result = spawnSync(process.execPath, [script], { cwd: directory, encoding: 'utf8', env: {
    ...process.env, GITHUB_EVENT_NAME: 'push', GITHUB_REF_TYPE: 'tag', GITHUB_REF_NAME: 'v0.1.0', GITHUB_OUTPUT: output,
  } });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(await readFile(output, 'utf8'), 'version=0.1.0\n');
});

test('CLI 版本不匹配时失败且不输出成功版本', async t => {
  const directory = await fixture(t);
  const output = path.join(directory, 'output.txt');
  const result = spawnSync(process.execPath, [script], { cwd: directory, encoding: 'utf8', env: {
    ...process.env, GITHUB_EVENT_NAME: 'push', GITHUB_REF_TYPE: 'tag', GITHUB_REF_NAME: 'v0.2.0', GITHUB_OUTPUT: output,
  } });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /tag|不一致/);
  await assert.rejects(readFile(output), { code: 'ENOENT' });
});

test('CLI 手动构建忽略所选分支名称，而普通分支 push 被拒绝', async t => {
  const directory = await fixture(t);
  const output = path.join(directory, 'output.txt');
  const env = { ...process.env, GITHUB_EVENT_NAME: 'workflow_dispatch', GITHUB_REF_TYPE: 'branch', GITHUB_REF_NAME: 'main', GITHUB_OUTPUT: output };
  assert.equal(spawnSync(process.execPath, [script], { cwd: directory, encoding: 'utf8', env }).status, 0);
  const pushed = spawnSync(process.execPath, [script], { cwd: directory, encoding: 'utf8', env: { ...env, GITHUB_EVENT_NAME: 'push' } });
  assert.equal(pushed.status, 1);
});
