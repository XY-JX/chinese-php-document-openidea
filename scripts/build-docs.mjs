import { lstat, mkdir, readFile, readdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { buildIndex, extractFunctions, rustTable } from './documents.mjs';
import { normalizeLegacyStub } from './legacy-stubs.mjs';

const { values } = parseArgs({ options: {
  source: { type: 'string' },
  out: { type: 'string', default: 'data' },
} });
if (!values.source) throw new Error('用法：node scripts/build-docs.mjs --source <中文存根目录> [--out data]');
const root = path.resolve(values.source);
if (!(await lstat(root)).isDirectory() || (await lstat(root)).isSymbolicLink()) {
  throw new Error('文档源必须是普通目录，不能是符号链接');
}

async function collect(directory) {
  const paths = [];
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    if (entry.isSymbolicLink()) throw new Error(`拒绝符号链接：${entry.name}`);
    if (entry.name === 'tests' || entry.name.startsWith('.')) continue;
    const filename = path.join(directory, entry.name);
    if (entry.isDirectory()) paths.push(...await collect(filename));
    else if (entry.isFile() && entry.name.endsWith('.php')) paths.push(filename);
  }
  return paths.sort();
}

const files = await collect(root);
const entries = [];
const normalizedFiles = [];
const decoder = new TextDecoder('utf-8', { fatal: true });
for (const filename of files) {
  const bytes = await readFile(filename);
  if (bytes.length > 10 * 1024 * 1024) throw new Error(`文件过大：${filename}`);
  const source = decoder.decode(bytes);
  if (source.includes('\0')) throw new Error(`源文件含 NUL 字符：${filename}`);
  const relative = path.relative(root, filename).split(path.sep).join('/');
  try {
    const normalized = normalizeLegacyStub(source, relative);
    if (normalized !== source) normalizedFiles.push(relative);
    entries.push(...extractFunctions(normalized, relative));
  } catch (error) {
    throw new Error(`解析 ${relative} 失败；不能静默丢弃函数`, { cause: error });
  }
}
const duplicateFunctions = [];
const index = buildIndex(entries, { onDuplicate: item => duplicateFunctions.push(item) });
for (const name of ['strlen', 'strpos', 'array_map', 'json_encode', 'mb_strlen']) {
  if (!Object.hasOwn(index, name)) throw new Error(`缺失必要中文文档：${name}`);
}
let abbreviated = 0;
for (const [name, entry] of Object.entries(index)) {
  if (Buffer.byteLength(entry.markdown, 'utf8') >= 56 * 1024) {
    // 不从代码围栏或 HTML 实体中间截断：超长条目仅保留安全标题和手册入口。
    abbreviated++;
    entry.markdown = `### ${name}\n\n该函数的历史中文文档较长，请查看 [PHP 官方中文手册](https://www.php.net/manual/zh/function.${name.replaceAll('_', '-')}.php)。`;
  }
}
const out = path.resolve(values.out);
await mkdir(out, { recursive: true });
await writeFile(path.join(out, 'functions.json'), JSON.stringify(index, null, 2) + '\n', 'utf8');
await writeFile(path.join(out, 'functions.rs'), rustTable(index), 'utf8');
const report = { files: files.length, declarations: entries.length, functions: Object.keys(index).length,
  abbreviated, normalizedFiles, duplicateFunctions,
  sourceCommit: 'b1fc4033c7d43a48a6ba6919cc4c8d8a93ab4438',
  limitations: '历史 PHP 4/5/7 文档；不含类方法；不保证 PHP 8+ 新函数和签名完整。' };
await writeFile(path.join(out, 'coverage.json'), JSON.stringify(report, null, 2) + '\n', 'utf8');
console.log(JSON.stringify(report, null, 2));
