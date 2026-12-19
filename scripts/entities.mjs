// 解析 php/doc-zh 的 DTD 风格实体（<!ENTITY name "...">）与 php/doc-en 的
// <entity name="...">...</entity> XML 风格实体，供函数页在解析前展开。

const BUILTIN = new Set(['amp', 'lt', 'gt', 'quot', 'apos']);
const CHAR_ENTITIES = new Map([
  ['nbsp', ' '], ['NewLine', '\n'], ['excl', '!'], ['num', '#'], ['dollar', '$'], ['percnt', '%'],
]);

function parseDtdEntities(text) {
  const out = [];
  const re = /<!ENTITY\s+([\w.:-]+)\s+("([^"]*)"|'([^']*)')\s*>/g;
  for (const m of text.matchAll(re)) out.push([m[1], m[3] ?? m[4] ?? '']);
  return out;
}

function parseXmlEntities(text) {
  const out = [];
  const re = /<entity\s+name="([^"]+)"\s*>([\s\S]*?)<\/entity>|<entity\s+name="([^"]+)"\s*\/>/g;
  for (const m of text.matchAll(re)) out.push([m[1] ?? m[3], m[2] ?? '']);
  return out;
}

// 每份文本同时识别 DTD（<!ENTITY …>）与 XML（<entity name>…）两种定义风格。
function parseEntities(text) {
  return [...parseDtdEntities(text), ...parseXmlEntities(text)];
}

const CJK = /[\u{4e00}-\u{9fff}]/u;
export function hasCJK(text) {
  return CJK.test(text);
}

// 汇总实体表；zh 优先，doc-en 仅作未定义实体的回退（类型词、URL 等中性文本）。
export function collectEntities(zhTexts, enTexts) {
  const map = new Map(CHAR_ENTITIES);
  for (const text of zhTexts) for (const [name, value] of parseEntities(text)) map.set(name, value);
  for (const text of enTexts) for (const [name, value] of parseEntities(text)) {
    if (!map.has(name)) map.set(name, value);
  }
  return map;
}

// URL 类实体不得中译：实体名属 url./link 类，或值以 http/https 开头（值即 URL）。
function isUrlEntity(name, value) {
  if (/^(?:url|link)(?:[._-]|$)/i.test(name)) return true;
  return /^\s*(?:https?:|ftp:|\/\/|www\.)/i.test(value);
}

/// doc-zh 全部 .ent 定义中「值含 CJK」的实体 = 共享中译覆盖表（官网渲染英文页
/// 时拼入的就是这些栏目/句式实体）；URL 类与纯英文值不进表，英文原值保留为兑底。
export function collectZhOverrides(zhTexts) {
  const map = collectEntities(zhTexts, []);
  const out = new Map();
  for (const [name, value] of map) {
    if (hasCJK(value) && !isUrlEntity(name, value)) out.set(name, value);
  }
  return out;
}

/// 覆盖叠加：base（英文值）之上的中译覆盖层，命中计数记在 .hits（name → 次数），
/// 供 coverage 的 zhEntityOverrides 核对混入规模。
export function overlayEntities(base, overrides) {
  class Overlay extends Map {
    constructor() {
      super(base);
      this.overrides = overrides;
      this.hits = new Map();
      for (const [name, value] of overrides) this.set(name, value);
    }
    get(name) {
      if (this.overrides.has(name)) this.hits.set(name, (this.hits.get(name) ?? 0) + 1);
      return super.get(name);
    }
  }
  return new Overlay();
}

/// doc-base 构建期机制的两类缺失实体（返回 { includeFiles, missingUsage, onMissing }）：
/// 1) 文件包含实体 dir.dir.file → dir/dir/file.xml，连字符/下划线两种拼法都试；
/// 2) 只出现在跳过章节的片段，由 registered 登记为空串。
/// zhIncludes 给出 doc-zh 同名文件：含 CJK 即用中译版（官网拼共享页的行为），
/// 英文文件内容保留为兑底；命中计数写入 zhHits。
export function makeOnMissing({
  registered = new Map(), missingUsage = new Map(), read,
  zhIncludes = null, zhHits = null,
} = {}) {
  const includeFiles = new Map();
  const clean = text => text.replace(/<\?xml[^>]*\?>/g, '').replace(/<!--[\s\S]*?-->/g, '');
  const onMissing = (entityName) => {
    const count = () => missingUsage.set(entityName, (missingUsage.get(entityName) ?? 0) + 1);
    if (registered.has(entityName)) { count(); return registered.get(entityName); }
    const variants = [entityName, entityName.replaceAll('-', '_'), entityName.replaceAll('_', '-')];
    const key = variants.find(name => includeFiles.has(name));
    if (key) {
      count();
      const zhFilename = zhIncludes && variants.map(name => zhIncludes.get(name)).find(Boolean);
      if (zhFilename) {
        const zhText = read(zhFilename, 'utf8');
        if (hasCJK(zhText)) {
          zhHits?.set(entityName, (zhHits?.get(entityName) ?? 0) + 1);
          return clean(zhText);
        }
      }
      return clean(read(includeFiles.get(key), 'utf8'));
    }
    return null;
  };
  return { includeFiles, missingUsage, onMissing };
}

// 只展开 CDATA 之外的引用；重复展开直到稳定，实体值可引用其他实体。
// onMissing(name) 处理表中缺失的引用：返回字符串则替换，返回 null/undefined 则报错。
// 典型缺失来自 doc-base 构建期机制：文件包含实体（dir.dir.file → dir/dir/file.xml）
// 与只出现在跳过章节的片段。
export function expandEntities(text, map, { maxPasses = 12, onMissing = null } = {}) {
  const parts = text.split(/(<!\[CDATA\[|\]\]>)/);
  let inCdata = false;
  const segments = parts.map(part => {
    if (part === '<![CDATA[') { inCdata = true; return part; }
    if (part === ']]>') { inCdata = false; return part; }
    return inCdata ? part : expandSegment(part, map, maxPasses, onMissing);
  });
  return segments.join('');
}

function expandSegment(text, map, maxPasses, onMissing) {
  let out = text;
  for (let pass = 0; pass < maxPasses; pass++) {
    let changed = false;
    out = out.replace(/&([\w.:-]+);/g, (whole, name) => {
      if (BUILTIN.has(name)) return whole;
      if (map.has(name)) {
        changed = true;
        return map.get(name);
      }
      const fallback = onMissing?.(name);
      if (fallback != null) {
        changed = true;
        return fallback;
      }
      throw new Error(`未定义的实体引用：&${name};`);
    });
    if (!changed) return out;
    if (pass === maxPasses - 1 && /&([\w.:-]+);/.test(out.replace(/&(amp|lt|gt|quot|apos);/g, ''))) {
      throw new Error('实体展开未收敛，可能存在循环引用');
    }
  }
  return out;
}
