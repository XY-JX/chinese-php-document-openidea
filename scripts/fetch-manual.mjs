// 只下载固定版本的文本数据并校验哈希，不执行下载内容里的任何代码。
// 文档：php/doc-zh（PHP 手册官方中文译本）；实体回退：php/doc-en 的 entities/。
import { appendFile, mkdir, mkdtemp, writeFile } from 'node:fs/promises';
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
  files: {
    'entities.acronyms.ent': { path: 'entities/entities.acronyms.ent', sha256: 'ab33320534831cba374a537f11d2352e47ff368a55c48bea73b3c0e3b87c82bf' },
    'entities.php.ent': { path: 'entities/entities.php.ent', sha256: '613ec3a4959b9bb91c91997cc3450145fdd5e2f97721084c0a36387a68afd6a7' },
    'entities.remove.ent': { path: 'entities/entities.remove.ent', sha256: '187b554b3108422f64ab04cd528c2258a6860f5302e51e817496c69e32a36a2e' },
    'entities.title.ent': { path: 'entities/entities.title.ent', sha256: '382d741b2bae9501404179bb2c42a6251562558e6fd935dc0634ddc82b680664' },
    'entities.url.ent': { path: 'entities/entities.url.ent', sha256: '1e429b41d1209d2a106def0a3dcda2efae1d45951a962d439e1a7a84b3416f2e' },
    'language-snippets.ent': { path: 'language-snippets.ent', sha256: '1daad9fdda17b810a01ed5e66935506fb74646aa3de42d76ce2df2379aa8bc5e' },
  },
};

const directory = await mkdtemp(path.join(tmpdir(), 'php-manual-zh-'));

async function download(url) {
  let failure;
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const response = await fetch(url, {
        headers: { 'User-Agent': 'chinese-php-document-builder' },
        signal: AbortSignal.timeout(60_000),
      });
      if (!response.ok) throw new Error(`HTTP ${response.status}：${url}`);
      const bytes = Buffer.from(await response.arrayBuffer());
      if (bytes.length > 32 * 1024 * 1024) throw new Error(`下载超过大小上限：${url}`);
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

const archiveUrl = `https://codeload.github.com/${DOC_ZH.repository}/tar.gz/${DOC_ZH.revision}`;
const archive = await download(archiveUrl);
verify(archive, DOC_ZH.archiveSha256, 'doc-zh 归档');
const archivePath = path.join(directory, 'doc-zh.tar.gz');
await writeFile(archivePath, archive);
await run('tar', ['-xzf', archivePath, '-C', directory]);

const enEntities = path.join(directory, 'en-entities');
await mkdir(enEntities);
for (const [name, spec] of Object.entries(DOC_EN.files)) {
  const bytes = await download(`https://raw.githubusercontent.com/${DOC_EN.repository}/${DOC_EN.revision}/${spec.path}`);
  verify(bytes, spec.sha256, `doc-en ${name}`);
  await writeFile(path.join(enEntities, name), bytes);
}

// 内置函数名单：php/doc-en 函数页文件名（连字符转下划线）。
const tree = JSON.parse((await download(
  `https://api.github.com/repos/${DOC_EN.repository}/git/trees/${DOC_EN.revision}?recursive=1`,
)).toString('utf8'));
if (tree.truncated) throw new Error('doc-en 目录树不完整');
const builtins = [...new Set(tree.tree
  .filter(entry => entry.type === 'blob' && /reference\/.+\/functions\/[^/]+\.xml$/.test(entry.path)
    && !entry.path.endsWith('/summary.xml'))
  .map(entry => entry.path.split('/').pop().slice(0, -4).replaceAll('-', '_')))]
  .filter(name => /^[a-z_][a-z0-9_]*$/.test(name))
  .sort();
if (builtins.length < 1000) throw new Error(`doc-en 内置函数名单数量异常：${builtins.length}`);
const builtinsPath = path.join(directory, 'builtins.json');
await writeFile(builtinsPath, JSON.stringify(builtins, null, 2) + '\n', 'utf8');

const source = path.join(directory, `doc-zh-${DOC_ZH.revision}`);
console.log(`已验证并解包官方中文译本：${source}`);
console.log(`doc-en 实体回退：${enEntities}`);
console.log(`内置函数名单：${builtins.length} 个 → ${builtinsPath}`);
if (process.env.GITHUB_OUTPUT) {
  await appendFile(process.env.GITHUB_OUTPUT,
    `source=${source}\nen_entities=${enEntities}\nbuiltins=${builtinsPath}\n`);
}
