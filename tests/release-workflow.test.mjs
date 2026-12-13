import assert from 'node:assert/strict';
import test from 'node:test';
import { readFile } from 'node:fs/promises';

const workflow = await readFile(new URL('../.github/workflows/build.yml', import.meta.url), 'utf8');
const release = workflow.match(/^  release:\r?\n([\s\S]*)$/m)?.[1];

test('自动触发仅限版本 tag，并保留手动入口', () => {
  assert.match(workflow, /push:\s*\n\s+tags:\s*\n\s+- ['"]v\*['"]/);
  assert.match(workflow, /workflow_dispatch:/);
  assert.doesNotMatch(workflow, /^\s+branches:/m);
});

test('只有依赖成功构建的 tag 发布任务拥有写权限', () => {
  assert.ok(release, '缺少独立 release job');
  assert.match(release, /needs: build/);
  assert.match(release, /github\.event_name == 'push'/);
  assert.match(release, /startsWith\(github\.ref, 'refs\/tags\/v'\)/);
  assert.match(release, /permissions:\s*\n\s+contents: write/);
  assert.match(workflow, /^permissions:\s*\n\s+contents: read/m);
  assert.equal((workflow.match(/contents: write/g) ?? []).length, 1);
});

test('产物文件名来自校验后的版本，没有固定旧版本或原始 tag shell 插值', () => {
  assert.match(workflow, /node scripts\/release-version\.mjs/);
  assert.match(workflow, /steps\.version\.outputs\.version/);
  assert.match(workflow, /xy-jx\.chinese-php-document-\$\{VERSION\}\.oiplugin/);
  assert.doesNotMatch(workflow, /xy-jx\.chinese-php-document-0\.1\.0\.oiplugin/);
  assert.doesNotMatch(workflow, /\$\{\{\s*github\.ref_name\s*\}\}/);
});

test('Release 先核对哈希，只创建远端已有 tag，不覆盖既有资产', () => {
  assert.ok(release);
  assert.match(release, /sha256sum --check SHA256SUMS/);
  assert.match(release, /gh release create/);
  assert.match(release, /--verify-tag/);
  assert.match(release, /--repo "\$GITHUB_REPOSITORY"/);
  assert.doesNotMatch(release, /--clobber|gh release delete|git push/);
});

test('官方 Actions 均固定到已核对的 Node 24 版本', () => {
  for (const sha of [
    'd23441a48e516b6c34aea4fa41551a30e30af803',
    '249970729cb0ef3589644e2896645e5dc5ba9c38',
    'b7c566a772e6b6bfb58ed0dc250532a479d7789f',
    '9000827ccba6bdab643e8b6fd33ac0654aef8333',
  ]) assert.ok(workflow.includes(sha), `缺少 Action 固定提交：${sha}`);
  assert.match(workflow, /node-version: '24'/);
});

test('文档构建走官方中文译本管线并随包保存覆盖率报告', () => {
  assert.match(workflow, /node scripts\/fetch-manual\.mjs/);
  assert.match(workflow, /node scripts\/build-docs\.mjs --source "\$SOURCE" --en-source "\$EN_SOURCE" --en-entities "\$EN_ENTITIES" --out data/);
  assert.match(workflow, /cp data\/coverage\.json artifacts\//);
  assert.match(workflow, /php\/doc-zh/);
});

test('翻译数据随发布自动取上游最新，提交号溯源而非硬编码', async () => {
  assert.match(workflow, /steps\.source\.outputs\.zh_rev/);
  assert.match(workflow, /steps\.source\.outputs\.en_rev/);
  assert.match(workflow, /steps\.source\.outputs\.zh_legacy_rev/);
  assert.doesNotMatch(workflow, /68527e1d|c3020fde/, 'toolchain.txt 不得硬编码数据提交号');
  const fetchManual = await readFile(new URL('../scripts/fetch-manual.mjs', import.meta.url), 'utf8');
  assert.match(fetchManual, /ls-remote/, '主来源按默认分支 HEAD 解析上游提交号');
  assert.match(fetchManual, /zh_rev=/, '解析出的提交号要输出给 toolchain.txt');
  assert.match(fetchManual, /mergeMissingExtensions/, '迁移期以固定快照整目录补缺失扩展');
  assert.match(fetchManual, /zh_legacy_rev=/, '兜底快照提交号也要输出溯源');
});

test('发行目录包含清单引用的设置 schema 与图标文件', () => {
  assert.match(workflow, /cp plugin\.toml LICENSE NOTICE\.md README\.md settings\.schema\.json/);
  assert.match(workflow, /settings\.schema\.json[^\n]* staging\//);
  assert.match(workflow, /icon\.svg[^\n]* staging\//);
});

test('发布后自动向登记仓库提审 PR（registry-pr）', () => {
  assert.match(workflow, /registry-pr:/);
  assert.match(workflow, /secrets\.PLUGIN_PR_TOKEN/);
  assert.match(workflow, /l0ng-ai\/openidea-plugins/);
  assert.match(workflow, /gh pr create --repo l0ng-ai\/openidea-plugins/);
  assert.match(workflow, /needs: \[build, release\]/);
});
