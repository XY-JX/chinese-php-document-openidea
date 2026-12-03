// 从 php/doc-zh 官方中文译本构建静态文档表：展开实体、解析 refentry、渲染 Markdown。
import { lstat, mkdir, readFile, readdir, writeFile } from 'node:fs/promises';
import { readFileSync as readSync } from 'node:fs';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { collectEntities, expandEntities } from './entities.mjs';
import { collectIds, parseXml, renderEntry, resolveIncludes, rustTable } from './refentry.mjs';

const { values } = parseArgs({ options: {
  source: { type: 'string' },
  'en-entities': { type: 'string' },
  builtins: { type: 'string' },
  out: { type: 'string', default: 'data' },
} });
if (!values.source) throw new Error('用法：node scripts/build-docs.mjs --source <doc-zh 目录> [--en-entities <doc-en entities 目录>] [--out data]');
const root = path.resolve(values.source);
if (!(await lstat(root)).isDirectory() || (await lstat(root)).isSymbolicLink()) {
  throw new Error('文档源必须是普通目录，不能是符号链接');
}

const CJK = /[㐀-鿿]/u;
const ABBREVIATE_BYTES = 56 * 1024;

async function collectFiles(directory, predicate) {
  const paths = [];
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    if (entry.isSymbolicLink()) throw new Error(`拒绝符号链接：${entry.name}`);
    if (entry.name.startsWith('.')) continue;
    const filename = path.join(directory, entry.name);
    if (entry.isDirectory()) paths.push(...await collectFiles(filename, predicate));
    else if (entry.isFile() && predicate(filename)) paths.push(filename);
  }
  return paths.sort();
}

const zhEntFiles = ['extensions.ent', 'language-defs.ent', 'language-snippets.ent'];
const zhTexts = [];
for (const name of zhEntFiles) zhTexts.push(await readFile(path.join(root, name), 'utf8'));
const enTexts = [];
if (values['en-entities']) {
  for (const name of (await readdir(path.resolve(values['en-entities']))).sort()) {
    if (name.endsWith('.ent')) enTexts.push(await readFile(path.join(values['en-entities'], name), 'utf8'));
  }
}
const entities = collectEntities(zhTexts, enTexts);

// doc-base 构建期机制的两类缺失实体：
// 1) 文件包含实体 dir.dir.file → dir/dir/file.xml；
// 2) 只出现在跳过章节（errors 等）的片段，登记为空串并在 coverage 中记录。
const includeFiles = new Map();
for (const filename of await collectFiles(path.join(root, 'reference'), name => name.endsWith('.xml'))) {
  const dotted = path.relative(root, filename).split(path.sep).join('/').replace(/\.xml$/, '').replaceAll('/', '.');
  includeFiles.set(dotted, filename);
}
const registeredMissing = new Map([
  ['errors.no.unusual.errors', ''],
  ['errors.no.unusual.warnings', ''],
]);
const missingUsage = new Map();
const onMissing = name => {
  const count = () => missingUsage.set(name, (missingUsage.get(name) ?? 0) + 1);
  if (registeredMissing.has(name)) { count(); return registeredMissing.get(name); }
  const filename = includeFiles.get(name);
  if (filename) {
    count();
    return readSync(filename, 'utf8')
      .replace(/<\?xml[^>]*\?>/g, '')
      .replace(/<!--[\s\S]*?-->/g, '');
  }
  return null;
};

const functionFiles = await collectFiles(path.join(root, 'reference'),
  filename => filename.endsWith('.xml') && !filename.endsWith('summary.xml')
    && /[/\\]functions[/\\]/.test(filename));
if (functionFiles.length < 100) throw new Error('上游函数页数量异常');

const entries = [];
const credits = new Set();
let includesResolved = 0;
let skippedUntranslated = 0;
const idIndex = new Map();
let skippedMethods = 0;
for (const filename of functionFiles) {
  const relative = path.relative(root, filename).split(path.sep).join('/');
  const raw = await readFile(filename, 'utf8');
  for (const m of raw.matchAll(/(?:CREDITS:|Maintainer:)\s*([^>]*?)\s*-->/g)) {
    for (const name of m[1].replace(/Status:.*$/, '').split(',')) {
      const clean = name.trim();
      if (clean) credits.add(clean);
    }
  }
  let doc;
  try {
    doc = parseXml(expandEntities(raw, entities, { onMissing }), relative);
  } catch (error) {
    throw new Error(`解析 ${relative} 失败；不能静默丢弃函数`, { cause: error });
  }
  collectIds(doc, idIndex);
  entries.push({ relative, raw, doc });
}
for (const entry of entries) includesResolved += resolveIncludes(entry.doc, idIndex);

const index = Object.create(null);
const duplicateFunctions = [];
for (const { relative, doc } of entries) {
  let rendered;
  try {
    rendered = renderEntry(doc);
  } catch (error) {
    throw new Error(`渲染 ${relative} 失败；不能静默丢弃函数`, { cause: error });
  }
  const searchable = `${rendered.title}\n${rendered.markdown}`;
  if (!CJK.test(searchable)) {
    skippedUntranslated += 1;
    continue;
  }
  // 不收录类方法（refname 形如 Class::method）与非全局函数名。
  if (rendered.name.includes('::') || rendered.name.includes('\\')) {
    skippedMethods += 1;
    continue;
  }
  if (!/^[a-z_][a-z0-9_]*$/.test(rendered.name) || ['__proto__', 'constructor', 'prototype'].includes(rendered.name)) {
    throw new Error(`不安全的函数名称：${rendered.name}（${relative}）`);
  }
  if (Object.hasOwn(index, rendered.name)) {
    const existing = index[rendered.name];
    if (existing.markdown === rendered.markdown) {
      duplicateFunctions.push({ name: rendered.name, sources: [existing.source, relative], identical: true });
      continue;
    }
    throw new Error(`重复函数：${rendered.name}；来源 ${existing.source} 与 ${relative} 正文不一致`);
  }
  index[rendered.name] = { markdown: rendered.markdown, title: rendered.title, source: relative };
}

for (const name of ['strlen', 'strpos', 'array_map', 'json_encode', 'mb_strlen']) {
  if (!Object.hasOwn(index, name)) throw new Error(`缺失必要中文文档：${name}`);
}

let abbreviated = 0;
for (const [name, entry] of Object.entries(index)) {
  if (Buffer.byteLength(entry.markdown, 'utf8') >= ABBREVIATE_BYTES) {
    abbreviated += 1;
    entry.markdown = `**${entry.title || name}**\n\n该函数的中文文档较长，请查看 [PHP 官方中文手册](https://www.php.net/manual/zh/function.${name.replaceAll('_', '-')}.php)。`;
  }
}

const sorted = Object.keys(index).sort();
// 内置函数名单：doc-en 全量函数名 ∪ 已收录函数名，供未翻译兜底判断。
const builtinSet = new Set(sorted);
if (values.builtins) {
  const names = JSON.parse(await readFile(path.resolve(values.builtins), 'utf8'));
  if (!Array.isArray(names) || names.length < 1000) throw new Error('内置函数名单异常');
  for (const name of names) {
    if (!/^[a-z_][a-z0-9_]*$/.test(name)) throw new Error(`不安全的内置函数名：${name}`);
    builtinSet.add(name);
  }
}
const builtins = [...builtinSet].sort();
const out = path.resolve(values.out);
await mkdir(out, { recursive: true });
await writeFile(path.join(out, 'functions.json'),
  JSON.stringify(Object.fromEntries(sorted.map(name => [name, index[name]])), null, 2) + '\n', 'utf8');
await writeFile(path.join(out, 'functions.rs'),
  rustTable(sorted.map(name => [name, index[name].markdown])), 'utf8');
await writeFile(path.join(out, 'builtins.rs'),
  '// 自动生成，请勿手工编辑。PHP 内置函数名单，来自 php/doc-en 函数页。\n'
  + 'pub(crate) static BUILTIN_NAMES: &[&str] = &[\n'
  + builtins.map(name => `    ${JSON.stringify(name)},`).join('\n') + '\n];\n', 'utf8');
const report = {
  source: 'php/doc-zh（PHP 手册官方中文译本）',
  files: functionFiles.length,
  functions: sorted.length,
  builtinNames: builtins.length,
  skippedUntranslated,
  skippedMethods,
  abbreviated,
  includesResolved,
  duplicateFunctions,
  missingEntities: Object.fromEntries([...missingUsage.entries()].sort()),
  credits: [...credits].sort((a, b) => a.localeCompare(b, 'zh-Hans-CN')),
  limitation: '仅收录含中文内容的顶层函数页；不收录类方法；跳过更新日志等非悬浮必需章节。',
};
await writeFile(path.join(out, 'coverage.json'), JSON.stringify(report, null, 2) + '\n', 'utf8');
console.log(JSON.stringify(report, null, 2));
