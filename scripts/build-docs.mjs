// 从 php/doc-zh 官方中文译本构建静态文档表：展开实体、解析 refentry、渲染 Markdown。
import { lstat, mkdir, readFile, readdir, writeFile } from 'node:fs/promises';
import { existsSync, readFileSync as readSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { checkBaseline } from './baseline.mjs';
import { collectEntities, collectZhOverrides, expandEntities, makeOnMissing, overlayEntities } from './entities.mjs';
import { collectIds, parseXml, renderAliasCard, renderConstant, renderEntry, resolveIncludes, rustTable, rustZTable } from './refentry.mjs';

const { values } = parseArgs({ options: {
  source: { type: 'string' },
  'en-source': { type: 'string' },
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

// 实体定义随上游布局演进（根级 extensions.ent / language-defs.ent → entities/*.ent），
// 一律收集树内全部 *.ent（根级、entities/、扩展级 reference/*/entities/），后者按文件序覆盖。
const zhTexts = [];
for (const file of await collectFiles(root, name => name.endsWith('.ent'))) {
  zhTexts.push(await readFile(file, 'utf8'));
}

const enTexts = [];
if (values['en-entities']) {
  // 兜底快照（legacy-*）的实体先加载，新版同名实体覆盖之。
  const enEntNames = (await readdir(path.resolve(values['en-entities']))).sort();
  for (const name of [...enEntNames.filter(n => n.startsWith('legacy-')), ...enEntNames.filter(n => !n.startsWith('legacy-'))]) {
    if (name.endsWith('.ent')) enTexts.push(await readFile(path.join(values['en-entities'], name), 'utf8'));
  }
}
const entities = collectEntities(zhTexts, enTexts);

// doc-base 构建期机制的两类缺失实体由 entities.mjs 的 makeOnMissing 处理：
// 1) 文件包含实体 dir.dir.file → dir/dir/file.xml；
// 2) 只出现在跳过章节（errors 等）的片段，登记为空串并在 coverage 中记录。
const registeredMissing = new Map([
  ['errors.no.unusual.errors', ''],
  ['errors.no.unusual.warnings', ''],
]);
const missingUsage = new Map();
const zhMissing = makeOnMissing({ registered: registeredMissing, missingUsage, read: readSync });
for (const filename of await collectFiles(path.join(root, 'reference'), name => name.endsWith('.xml'))) {
  const dotted = path.relative(root, filename).split(path.sep).join('/').replace(/\.xml$/, '').replaceAll('/', '.');
  zhMissing.includeFiles.set(dotted, filename);
}
const onMissing = zhMissing.onMissing;

const functionFiles = await collectFiles(path.join(root, 'reference'),
  filename => filename.endsWith('.xml') && !filename.endsWith('summary.xml')
    && /[/\\]functions[/\\]/.test(filename));
if (functionFiles.length < 100) throw new Error('上游函数页数量异常');

const entries = [];
const credits = new Set();
let includesResolved = 0;
let aliasCards = 0;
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

/// doc-en 的 alias 页：refpurpose 为「Alias of X」或正文含「is an alias of」；
/// 实体中译混入后 &Alias; 展开为「别名」，两种形态都要识别（别名卡对齐官网）。
function aliasTarget(purpose, markdown) {
  const hit = purpose.match(/^alias of:?\s*(.+)$/i)
    ?? purpose.match(/^别名\s*[：:]?\s*(.+)$/)
    ?? markdown.match(/is an alias of:?\s*`?([^`\n]+?)`?\s*\.?\s*$/im)
    ?? markdown.match(/此函数是该函数的别名[：:]\s*`?([^`\n]+?)`?\s*\.?\s*$/im);
  if (!hit) return null;
  return hit[1].trim().replace(/`/g, '').replace(/\(\)\s*\.?$/, '').replace(/\.$/, '').trim() || null;
}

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

// 英文原文兜底：doc-en 函数页中未收录中文翻译的条目原样渲染；
// 共享实体/共享页 include 按官网行为混入 doc-zh 中译（栏目标题、句式实体等）。
let entitiesEn = new Map();
const indexEn = Object.create(null);
const enPageNames = new Set();
let enMissing = null;
const zhIncludeHits = new Map();
if (values['en-source']) {
  const enRoot = path.resolve(values['en-source']);
  const enEntityTexts = [...enTexts];
  for (const filename of await collectFiles(path.join(enRoot, 'reference'),
    filename => filename.endsWith(`${path.sep}entities.ent`) || filename.endsWith('/entities.ent'))) {
    enEntityTexts.push(await readFile(filename, 'utf8'));
  }
  entitiesEn = overlayEntities(collectEntities(enEntityTexts, []), collectZhOverrides(zhTexts));
  enMissing = makeOnMissing({
    registered: registeredMissing, missingUsage, read: readSync,
    zhIncludes: zhMissing.includeFiles, zhHits: zhIncludeHits,
  });
  for (const filename of await collectFiles(path.join(enRoot, 'reference'), name => name.endsWith('.xml'))) {
    const dotted = path.relative(enRoot, filename).split(path.sep).join('/').replace(/\.xml$/, '').replaceAll('/', '.');
    enMissing.includeFiles.set(dotted, filename);
  }
  const enFiles = await collectFiles(path.join(enRoot, 'reference'),
    filename => filename.endsWith('.xml') && !filename.endsWith('summary.xml')
      && /[/\\]functions[/\\]/.test(filename));
  const enEntries = [];
  const enIdIndex = new Map();
  const referenced = new Set();
  for (const filename of enFiles) {
    const relative = path.relative(enRoot, filename).split(path.sep).join('/');
    enPageNames.add(path.basename(filename, '.xml').replaceAll('-', '_'));
    const raw = await readFile(filename, 'utf8');
    for (const m of raw.matchAll(/xpointer="([^"]*)"/g)) {
      const inner = m[1].replace(/^(?:xmlns\([^)]*\)\s*)?xpointer\((.+)\)$/s, '$1');
      const idMatch = inner.match(/^id\('([^']+)'\)/);
      if (idMatch) referenced.add(idMatch[1]);
      else if (/^[\w.-]+$/.test(inner)) referenced.add(inner);
    }
    let doc;
    try {
      doc = parseXml(expandEntities(raw, entitiesEn, { onMissing: enMissing.onMissing }), relative);
    } catch (error) {
      throw new Error(`解析英文原文 ${relative} 失败`, { cause: error });
    }
    collectIds(doc, enIdIndex);
    enEntries.push({ relative, doc });
  }
  // 跨页 xi:include 目标：全树登记 xml:id 位置，按需补解析目标页。
  const idFiles = new Map();
  for (const filename of await collectFiles(path.join(enRoot, 'reference'), name => name.endsWith('.xml'))) {
    if (enFiles.includes(filename)) continue;
    const text = await readFile(filename, 'utf8');
    for (const m of text.matchAll(/xml:id="([^"]+)"/g)) idFiles.set(m[1], filename);
  }
  for (const id of referenced) {
    if (enIdIndex.has(id)) continue;
    const filename = idFiles.get(id);
    if (!filename) throw new Error(`未知的 xi:include 目标：${id}`);
    const relative = path.relative(enRoot, filename).split(path.sep).join('/');
    const doc = parseXml(
      expandEntities(await readFile(filename, 'utf8'), entitiesEn, { onMissing: enMissing.onMissing }), relative);
    collectIds(doc, enIdIndex);
  }
  for (const entry of enEntries) resolveIncludes(entry.doc, enIdIndex);
  for (const { relative, doc } of enEntries) {
    const rendered = renderEntry(doc, { language: 'en' });
    if (!/^[a-z_][a-z0-9_]*$/.test(rendered.name)) continue;
    if (Object.hasOwn(index, rendered.name)) continue;
    // 英文 alias 页官网只出「别名 X」壳——合成中文别名卡对齐站点观感（审计 P1）。
    const aliasTo = aliasTarget(rendered.title, rendered.markdown);
    if (aliasTo) {
      const card = renderAliasCard(rendered.name, aliasTo);
      index[card.name] = { markdown: card.markdown, title: card.title, source: `alias:${relative}` };
      aliasCards += 1;
      continue;
    }
    if (Object.hasOwn(indexEn, rendered.name)) {
      if (indexEn[rendered.name].markdown !== rendered.markdown) {
        throw new Error(`英文原文重复函数：${rendered.name}（${relative}）`);
      }
      continue;
    }
    indexEn[rendered.name] = { markdown: rendered.markdown, title: rendered.title, source: `en:${relative}` };
  }
}

for (const name of ['strlen', 'strpos', 'array_map', 'json_encode', 'mb_strlen']) {
  if (!Object.hasOwn(index, name)) throw new Error(`缺失必要中文文档：${name}`);
}

// 常量条目：constants.xml 的 varlistentry，保留原始大小写。
async function collectConstants(rootPath, entityMap, onMissingFn, language) {
  const files = await collectFiles(path.join(rootPath, 'reference'), filename => filename.endsWith('constants.xml'));
  const docs = [];
  const idIndex = new Map();
  for (const filename of files) {
    const doc = parseXml(
      expandEntities(await readFile(filename, 'utf8'), entityMap, { onMissing: onMissingFn }), filename);
    collectIds(doc, idIndex);
    docs.push({ filename, doc });
  }
  for (const { doc } of docs) resolveIncludes(doc, idIndex);
  const out = new Map();
  for (const { doc } of docs) {
    const pageId = doc.documentElement?.getAttribute?.('xml:id') ?? '';
    const entries = [];
    const scan = node => {
      for (let child = node.firstChild; child; child = child.nextSibling) {
        if (child.nodeType !== 1) continue;
        if (child.localName === 'varlistentry') entries.push(child);
        else scan(child);
      }
    };
    scan(doc.documentElement ?? doc);
    for (const entry of entries) {
      const rendered = renderConstant(entry, { language, pageId });
      if (rendered && !out.has(rendered.name)) out.set(rendered.name, rendered.markdown);
    }
  }
  return out;
}
const constantsZh = await collectConstants(root, entities, onMissing, 'zh');
const constantsEn = values['en-source']
  ? await collectConstants(path.resolve(values['en-source']), entitiesEn, enMissing.onMissing, 'en')
  : new Map();
for (const name of constantsZh.keys()) constantsEn.delete(name);

let abbreviated = 0;
for (const entry of [...Object.values(index), ...Object.values(indexEn)]) {
  if (Buffer.byteLength(entry.markdown, 'utf8') >= ABBREVIATE_BYTES) {
    abbreviated += 1;
    entry.markdown = `**${entry.title || '文档较长'}**\n\n该函数的文档较长，请查看 [PHP 官方手册](https://www.php.net/manual/zh/function.${entry.source.replace(/^en:/, '').split('/').pop().replace(/\.xml$/, '').replaceAll('-', '_').replaceAll('_', '-')}.php)。`;
  }
}

const sorted = Object.keys(index).sort();
const sortedEn = Object.keys(indexEn).sort();
const sortedConst = [...constantsZh.keys()].sort();
const sortedConstEn = [...constantsEn.keys()].sort();
// 内置函数名单：doc-en 函数页文件名 ∪ 已收录函数名，供兜底判断。
const builtins = [...new Set([...sorted, ...enPageNames])].sort();
if (builtins.length < 1000) throw new Error(`内置函数名单数量异常：${builtins.length}`);
// 新旧连续性护栏：条目骤降说明上游重组且迁移期兜底没接住；有意重组时确认后更新基线。
{
  const baselinePath = path.join(path.dirname(fileURLToPath(import.meta.url)), 'data-baseline.json');
  if (existsSync(baselinePath)) {
    const baseline = JSON.parse(await readFile(baselinePath, 'utf8'));
    const problems = checkBaseline(
      { builtinNames: builtins.length, functions: sorted.length, constantsTotal: sortedConst.length + sortedConstEn.length },
      baseline,
    );
    if (problems.length) {
      throw new Error(
        `条目数较 scripts/data-baseline.json 骤降：${problems.join('；')}。`
        + '若为上游有意重组（如扩展迁出），确认迁移期兜底后更新该基线文件再发布。',
      );
    }
  }
}
const out = path.resolve(values.out);
await mkdir(out, { recursive: true });
await writeFile(path.join(out, 'functions.json'),
  JSON.stringify(Object.fromEntries(sorted.map(name => [name, index[name]])), null, 2) + '\n', 'utf8');
for (const [file, blob, symbol, rows] of [
  ['functions.rs', 'functions.z', 'DOCUMENTS', sorted.map(name => [name, index[name].markdown])],
  ['functions_en.rs', 'functions_en.z', 'DOCUMENTS_EN', sortedEn.map(name => [name, indexEn[name].markdown])],
  ['constants.rs', 'constants.z', 'CONSTANTS', sortedConst.map(name => [name, constantsZh.get(name)])],
  ['constants_en.rs', 'constants_en.z', 'CONSTANTS_EN', sortedConstEn.map(name => [name, constantsEn.get(name)])],
]) {
  const z = rustZTable(rows, symbol, blob);
  await writeFile(path.join(out, file), z.rs, 'utf8');
  await writeFile(path.join(out, blob), z.blob);
}
await writeFile(path.join(out, 'builtins.rs'),
  '// 自动生成，请勿手工编辑。PHP 内置函数名单，来自 php/doc-en 函数页。\n'
  + 'pub(crate) static BUILTIN_NAMES: &[&str] = &[\n'
  + builtins.map(name => `    ${JSON.stringify(name)},`).join('\n') + '\n];\n', 'utf8');
const report = {
  source: 'php/doc-zh（PHP 手册官方中文译本）',
  files: functionFiles.length,
  functions: sorted.length,
  englishEntries: sortedEn.length,
  constants: sortedConst.length,
  constantsEnglish: sortedConstEn.length,
  builtinNames: builtins.length,
  aliasCards,
  skippedUntranslated,
  skippedMethods,
  abbreviated,
  includesResolved,
  zhEntityOverrides: new Set([...(entitiesEn.hits?.keys() ?? []), ...zhIncludeHits.keys()]).size,
  duplicateFunctions,
  missingEntities: Object.fromEntries([...missingUsage.entries()].sort()),
  credits: [...credits].sort((a, b) => a.localeCompare(b, 'zh-Hans-CN')),
  limitation: '仅收录含中文内容的顶层函数页；不收录类方法；跳过更新日志等非悬浮必需章节。',
};
await writeFile(path.join(out, 'coverage.json'), JSON.stringify(report, null, 2) + '\n', 'utf8');
console.log(JSON.stringify(report, null, 2));
