// 只下载固定版本的文本数据，不执行下载目录里的任何代码。
import { appendFile, mkdir, mkdtemp, writeFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { tmpdir } from 'node:os';
import path from 'node:path';

const revision = 'b1fc4033c7d43a48a6ba6919cc4c8d8a93ab4438';
const sdkRevision = 'ba880dac06a921162ae71c0f402c3655096bb1c2';
const repository = 'fw6669998/php-doc';
const prefix = 'doc_plugin/src/library/';
const directory = await mkdtemp(path.join(tmpdir(), 'php-doc-data-'));
const library = path.join(directory, 'library');
await mkdir(library);

async function download(url) {
  let failure;
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const response = await fetch(url, {
        headers: { 'User-Agent': 'php-document-data-builder' },
        signal: AbortSignal.timeout(45_000),
      });
      if (!response.ok) throw new Error(`HTTP ${response.status}：${url}`);
      const length = Number(response.headers.get('content-length') ?? 0);
      if (length > 10 * 1024 * 1024) throw new Error(`下载超过大小上限：${url}`);
      const bytes = Buffer.from(await response.arrayBuffer());
      if (bytes.length > 10 * 1024 * 1024) throw new Error(`下载超过大小上限：${url}`);
      return bytes;
    } catch (error) {
      failure = error;
      if (attempt < 2) await new Promise(resolve => setTimeout(resolve, 1000 * (attempt + 1)));
    }
  }
  throw failure;
}

const tree = JSON.parse((await download(`https://api.github.com/repos/${repository}/git/trees/${revision}?recursive=1`)).toString('utf8'));
if (tree.truncated || !Array.isArray(tree.tree)) throw new Error('远端目录树不完整');
const files = tree.tree.filter(entry => entry.type === 'blob' && entry.path.startsWith(prefix)
  && entry.path.endsWith('.php') && !entry.path.slice(prefix.length).split('/').includes('tests'));
if (files.length < 100) throw new Error('上游数据文件数量异常');
let cursor = 0;
await Promise.all(Array.from({ length: 6 }, async () => {
  while (cursor < files.length) {
    const entry = files[cursor++];
    const relative = entry.path.slice(prefix.length);
    if (!relative.split('/').every(part => /^[a-zA-Z0-9_.-]+$/.test(part) && part !== '.' && part !== '..')) {
      throw new Error(`不安全的数据路径：${relative}`);
    }
    if (entry.mode !== '100644') throw new Error(`源文件不是普通文本文件：${relative}`);
    const bytes = await download(`https://raw.githubusercontent.com/${repository}/${revision}/${entry.path}`);
    const digest = createHash('sha1').update(`blob ${bytes.length}\0`).update(bytes).digest('hex');
    if (digest !== entry.sha) throw new Error(`Git blob 校验失败：${relative}`);
    const filename = path.join(library, relative);
    await mkdir(path.dirname(filename), { recursive: true });
    await writeFile(filename, bytes, { flag: 'wx' });
  }
}));
// Apache-2.0 全文取自固定 SDK 提交，仅作为文本附在发行包声明中。
const apache = await download(`https://raw.githubusercontent.com/l0ng-ai/openidea/${sdkRevision}/LICENSE`);
if (!apache.toString('utf8').includes('Apache License')) throw new Error('Apache 许可文本校验失败');
await writeFile(path.join(directory, 'APACHE-2.0.txt'), apache, { flag: 'wx' });
await writeFile(path.join(directory, 'source.json'), JSON.stringify({ repository, revision, files: files.length }, null, 2));
console.log(`已验证并下载 ${files.length} 个 PHP 文本文件：${library}`);
if (process.env.GITHUB_OUTPUT) {
  await appendFile(process.env.GITHUB_OUTPUT, `library=${library}\napache=${path.join(directory, 'APACHE-2.0.txt')}\n`);
}
