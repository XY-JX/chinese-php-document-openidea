// 发布构建时解析上游默认分支 HEAD，按提交号（内容寻址）下载最新文本数据；解析出的
// 提交号经 GITHUB_OUTPUT 记入 toolchain.txt 供溯源。不执行下载内容里的任何代码。
//
// 迁移期兜底：上游正把整套 PECL 扩展文档迁往独立仓库（migrated-extensions），主仓库
// 最新树已不含它们。对"整个 reference/<ext> 目录缺失"的扩展，用固定快照（哈希校验）
// 整目录补回，保证条目只增不减；两条数据来源的提交号都记入 toolchain.txt。
// 文档：php/doc-zh（PHP 手册官方中文译本）；原文与实体回退：php/doc-en。
import { appendFile, copyFile, cp, mkdir, mkdtemp, readdir, writeFile } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { createHash } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const run = promisify(execFile);

const DOC_ZH = { repository: 'php/doc-zh', prefix: 'doc-zh', env: 'DOC_ZH_REV' };
const DOC_EN = { repository: 'php/doc-en', prefix: 'doc-en', env: 'DOC_EN_REV' };
const LEGACY_ZH = {
  repository: 'php/doc-zh',
  prefix: 'doc-zh-legacy',
  revision: '68527e1ddb0ac62a31cde2bd10c0095a3c10bc3c',
  archiveSha256: '59afe98bcfcbe4753c73d8f42b292e18f46db6303d099ce953634a3d9738b88b',
};
const LEGACY_EN = {
  repository: 'php/doc-en',
  prefix: 'doc-en-legacy',
  revision: 'c3020fde9f8101f72fec121f96873d7eb3e0f6a2',
  archiveSha256: '7cc4284e6fa20fda92901fbe233517b607bfd8be8197c579470c7b60c4965dfb',
};

// 工作目录放项目同级 `work\`（不写 C 盘 %TEMP%）：归档 + 解包可达数百 MB。
// 目录名带随机后缀互不覆盖；用完整体删除（prerelease 的数据演练会自动清）。
const projectRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const workBase = path.join(projectRoot, '..', 'work');
await mkdir(workBase, { recursive: true });
const directory = await mkdtemp(path.join(workBase, 'php-manual-'));

async function download(url) {
  let failure;
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const response = await fetch(url, {
        headers: { 'User-Agent': 'chinese-php-document-builder' },
        signal: AbortSignal.timeout(90_000),
      });
      if (!response.ok) throw new Error(`HTTP ${response.status}：${url}`);
      const bytes = Buffer.from(await response.arrayBuffer());
      if (bytes.length > 64 * 1024 * 1024) throw new Error(`下载超过大小上限：${url}`);
      return bytes;
    } catch (error) {
      failure = error;
      if (attempt < 2) await new Promise(resolve => setTimeout(resolve, 1000 * (attempt + 1)));
    }
  }
  throw failure;
}

/// 默认分支 HEAD 的提交号：下载按它内容寻址，溯源也记它。
/// 应急兼容阀：`DOC_ZH_REV` / `DOC_EN_REV` 可钉回指定提交（上游故障时保发布）。
async function resolveHead(repository, envName) {
  const pinned = (envName && process.env[envName] ? process.env[envName] : '').trim();
  if (pinned) {
    if (!/^[0-9a-f]{7,40}$/.test(pinned)) throw new Error(`${envName} 不是提交号：${pinned}`);
    console.log(`${repository} 经 ${envName} 钉回提交：${pinned}`);
    return pinned;
  }
  const { stdout } = await run('git', ['ls-remote', `https://github.com/${repository}`, 'HEAD']);
  const sha = stdout.trim().split(/\s+/)[0] ?? '';
  if (!/^[0-9a-f]{40}$/.test(sha)) throw new Error(`${repository} HEAD 解析失败：${sha || '(空)'}`);
  return sha;
}

function verify(bytes, expected, label) {
  const digest = createHash('sha256').update(bytes).digest('hex');
  if (digest !== expected) throw new Error(`${label} 校验失败：${digest} != ${expected}`);
}

/// 取数解包：`spec.revision` 给定则用固定快照（哈希校验），否则解析默认分支 HEAD。
async function fetchArchive(spec) {
  const revision = spec.revision ?? await resolveHead(spec.repository, spec.env);
  const bytes = await download(`https://codeload.github.com/${spec.repository}/tar.gz/${revision}`);
  if (spec.archiveSha256) verify(bytes, spec.archiveSha256, `${spec.repository} 归档`);
  const archivePath = path.join(directory, `${spec.prefix}.tar.gz`);
  await writeFile(archivePath, bytes);
  await run('tar', ['-xzf', archivePath, '-C', directory]);
  // codeload 解包目录固定为 {仓库名}-{提交号}，与 prefix 无关。
  return { revision, dir: path.join(directory, `${spec.repository.split('/')[1]}-${revision}`) };
}

/// 迁移期兜底：整目录缺失的 reference/<ext> 从快照树补回（新树同名目录一律不覆盖）。
/// 目录在但缺 functions/*.xml 的（gettext/imap/zlib/mysqli 型：新树留了壳、函数页迁走）
/// 按页补缺——只新增缺失文件、绝不覆盖新树已有页（0.5.20 审计 P1）。
/// 迁移扩展的实体定义在快照的根级 *.ent 里（新树已删），一并补入：
/// zh 放 _legacy-entities/（文件序最先、新定义覆盖），en 放 legacy- 前缀（同理）。
async function mergeMissingExtensions(target, legacy, legacyEntTarget, prefix = '') {
  const targetRef = path.join(target, 'reference');
  const legacyRef = path.join(legacy, 'reference');
  const copied = [];
  for (const name of (await readdir(legacyRef)).sort()) {
    if (name.startsWith('.')) continue;
    if (!existsSync(path.join(targetRef, name))) {
      await cp(path.join(legacyRef, name), path.join(targetRef, name), { recursive: true });
      copied.push(name);
    }
  }
  // 按页补缺：同名扩展目录里的 functions/*.xml（新树缺、快照有 → 只补缺失页）。
  for (const name of (await readdir(legacyRef)).sort()) {
    if (name.startsWith('.')) continue;
    const legacyFn = path.join(legacyRef, name, 'functions');
    const targetFn = path.join(targetRef, name, 'functions');
    if (!existsSync(legacyFn) || !existsSync(targetFn)) continue;
    for (const page of (await readdir(legacyFn)).sort()) {
      if (!page.endsWith('.xml')) continue;
      if (existsSync(path.join(targetFn, page))) continue;
      await copyFile(path.join(legacyFn, page), path.join(targetFn, page));
      copied.push(`${name}/functions/${page}`);
    }
  }
  await mkdir(legacyEntTarget, { recursive: true });
  // 根级与 entities/ 下的实体定义都要回补：迁移扩展的 URL/缩写等实体多在 entities/。
  const legacyEntFiles = [
    ...(await readdir(legacy)).filter(n => n.endsWith('.ent')).map(n => path.join(legacy, n)),
    ...((existsSync(path.join(legacy, 'entities')))
      ? (await readdir(path.join(legacy, 'entities'))).filter(n => n.endsWith('.ent')).map(n => path.join(legacy, 'entities', n))
      : []),
  ];
  for (const file of legacyEntFiles) {
    await copyFile(file, path.join(legacyEntTarget, `${prefix}${path.basename(file)}`));
  }
  return copied;
}

const zh = await fetchArchive(DOC_ZH);
const en = await fetchArchive(DOC_EN);
const legacyZh = await fetchArchive(LEGACY_ZH);
const legacyEn = await fetchArchive(LEGACY_EN);
const zhSource = zh.dir;
const enSource = en.dir;

const zhBackfilled = await mergeMissingExtensions(zhSource, legacyZh.dir, path.join(zhSource, '_legacy-entities'));
const enBackfilled = await mergeMissingExtensions(enSource, legacyEn.dir, path.join(directory, 'en-entities'), 'legacy-');

// 实体回退：doc-en 的 entities/*.ent 与 language-snippets.ent 汇入单独目录。
const enEntities = path.join(directory, 'en-entities');
await mkdir(enEntities, { recursive: true });
for (const name of await readdir(path.join(enSource, 'entities'))) {
  if (name.endsWith('.ent')) await copyFile(path.join(enSource, 'entities', name), path.join(enEntities, name));
}
await copyFile(path.join(enSource, 'language-snippets.ent'), path.join(enEntities, 'language-snippets.ent'));

const count = (await readdir(path.join(enSource, 'reference'))).length;
if (count < 50) throw new Error('doc-en reference 目录异常');

console.log(`已解包官方中文译本（${DOC_ZH.repository}@${zh.revision}）：${zhSource}`);
console.log(`已解包官方英文原文（${DOC_EN.repository}@${en.revision}）：${enSource}`);
console.log(`迁移期兜底（${LEGACY_ZH.revision.slice(0, 7)} / ${LEGACY_EN.revision.slice(0, 7)}）补回扩展：zh=${zhBackfilled.join(',') || '无'} en=${enBackfilled.join(',') || '无'}`);
console.log(`doc-en 实体回退：${enEntities}`);
if (process.env.GITHUB_OUTPUT) {
  await appendFile(process.env.GITHUB_OUTPUT,
    `source=${zhSource}\nen_source=${enSource}\nen_entities=${enEntities}\n`
    + `zh_rev=${zh.revision}\nen_rev=${en.revision}\n`
    + `zh_legacy_rev=${LEGACY_ZH.revision}\nen_legacy_rev=${LEGACY_EN.revision}\n`);
}
