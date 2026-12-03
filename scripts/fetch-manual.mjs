// 只下载固定版本的文本数据并校验哈希，不执行下载内容里的任何代码。
// 文档：php/doc-zh（PHP 手册官方中文译本）；原文与实体回退：php/doc-en。
import { appendFile, copyFile, mkdir, mkdtemp, readdir, writeFile } from 'node:fs/promises';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { createHash } from 'node:crypto';
import { tmpdir } from 'node:os';
import path from 'node:path';

const run = promisify(execFile);

const DOC_ZH = {
  repository: 'php/doc-zh',
  revision: '68527e1ddb0ac62a31cde2bd10c0095a3c10bc3c',
  archiveSha256: '59afe98bcfcbe4753c73d8f42b292e18f46db6303d099ce953634a3d9738b88b',
};
const DOC_EN = {
  repository: 'php/doc-en',
  revision: 'c3020fde9f8101f72fec121f96873d7eb3e0f6a2',
  archiveSha256: '7cc4284e6fa20fda92901fbe233517b607bfd8be8197c579470c7b60c4965dfb',
};

const directory = await mkdtemp(path.join(tmpdir(), 'php-manual-'));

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

function verify(bytes, expected, label) {
  const digest = createHash('sha256').update(bytes).digest('hex');
  if (digest !== expected) throw new Error(`${label} 校验失败：${digest} != ${expected}`);
}

async function fetchArchive(spec, prefix) {
  const bytes = await download(`https://codeload.github.com/${spec.repository}/tar.gz/${spec.revision}`);
  verify(bytes, spec.archiveSha256, `${spec.repository} 归档`);
  const archivePath = path.join(directory, `${prefix}.tar.gz`);
  await writeFile(archivePath, bytes);
  await run('tar', ['-xzf', archivePath, '-C', directory]);
  return path.join(directory, `${prefix}-${spec.revision}`);
}

const zhSource = await fetchArchive(DOC_ZH, 'doc-zh');
const enSource = await fetchArchive(DOC_EN, 'doc-en');

// 实体回退：doc-en 的 entities/*.ent 与 language-snippets.ent 汇入单独目录。
const enEntities = path.join(directory, 'en-entities');
await mkdir(enEntities);
for (const name of await readdir(path.join(enSource, 'entities'))) {
  if (name.endsWith('.ent')) await copyFile(path.join(enSource, 'entities', name), path.join(enEntities, name));
}
await copyFile(path.join(enSource, 'language-snippets.ent'), path.join(enEntities, 'language-snippets.ent'));

const count = (await readdir(path.join(enSource, 'reference'))).length;
if (count < 50) throw new Error('doc-en reference 目录异常');

console.log(`已验证并解包官方中文译本：${zhSource}`);
console.log(`已验证并解包官方英文原文：${enSource}`);
console.log(`doc-en 实体回退：${enEntities}`);
if (process.env.GITHUB_OUTPUT) {
  await appendFile(process.env.GITHUB_OUTPUT,
    `source=${zhSource}\nen_source=${enSource}\nen_entities=${enEntities}\n`);
}
