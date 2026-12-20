// DocBook 函数页（refentry）解析与 Markdown 渲染。
// 布局：中文标题置顶 → 签名 → 官方中文章节（说明/参数/返回值/示例/注释/参见）→ 手册入口。

import { DOMParser } from '@xmldom/xmldom';

export const MANUAL_ZH = 'https://www.php.net/manual/zh';
const MANUAL_EN = 'https://www.php.net/manual/en';
const MANUAL_LABELS = { zh: 'PHP 官方中文手册', en: 'PHP Manual' };

const SECTION_ORDER = ['description', 'parameters', 'returnvalues', 'examples', 'notes', 'seealso'];
const SECTION_FALLBACK = {
  description: '说明', parameters: '参数', returnvalues: '返回值',
  examples: '示例', notes: '注释', seealso: '参见',
};
const NOTE_LABELS = { note: '注意', warning: '警告', caution: '小心', tip: '提示', important: '重要' };
const BLOCK_TAGS = new Set([
  'variablelist', 'itemizedlist', 'orderedlist', 'simplelist', 'note', 'warning', 'caution',
  'tip', 'important', 'programlisting', 'screen', 'example', 'informalexample',
  'table', 'informaltable', 'segmentedlist',
]);
const CODE_TAGS = new Set([
  'parameter', 'type', 'constant', 'literal', 'classname', 'methodname', 'function',
  'exceptionname', 'interfacename', 'enumname', 'varname', 'filename', 'command',
  'userinput', 'computeroutput', 'code', 'envar', 'option', 'property', 'modifier',
]);

export function parseXml(text, source) {
  let error;
  const doc = new DOMParser({
    onError(level, message) { if (level === 'error' || level === 'fatalError') error = new Error(`${source}: ${message}`); },
  }).parseFromString(text, 'application/xml');
  if (error) throw error;
  return doc;
}

export function collectIds(doc, index) {
  const visit = node => {
    if (node.nodeType === 1) {
      const id = node.getAttribute?.('xml:id');
      if (id) index.set(id, node);
    }
    for (let child = node.firstChild; child; child = child.nextSibling) {
      if (child.nodeType === 1) visit(child);
    }
  };
  visit(doc.documentElement ?? doc);
  return index;
}

const XPOINTER_CALL = /^(?:xmlns\([^)]*\)\s*)?xpointer\((.+)\)$/;
const ID_REFSECT = /^id\('([^']+)'\)\/db:refsect1\[@role='([^']+)'\](\/\*|\/\.)?$/;
// id(...)/refsect1[@role=...]//db:elem[db:sub[text()='v']] 或再深一层 db:sub2[text()='v']。
const ID_PREDICATE = /^id\('([^']+)'\)\/db:refsect1\[@role='([^']+)'\]\/\/db:(\w+)\[db:(\w+)(?:\[db:(\w+)\[text\(\)='([^']+)'\]\]|\[text\(\)='([^']+)'\])\]\/\.$/;
// id(...)/refsect1[@role=...]/descendant::db:elem[N] —— 第 N 个（1 起）同名后代。
const ID_POSITIONAL = /^id\('([^']+)'\)\/db:refsect1\[@role='([^']+)'\]\/descendant::db:(\w+)\[(\d+)\]$/;
// id(...)/refsect1[@role=...]//db:elem/. —— 全部同名后代。
const ID_DESCENDANT = /^id\('([^']+)'\)\/db:refsect1\[@role='([^']+)'\]\/\/db:(\w+)\/\.$/;
const BARE_ID = /^[\w.-]+$/;

function findSections(root, role) {
  const sections = [];
  const scan = node => {
    for (let child = node.firstChild; child; child = child.nextSibling) {
      if (child.nodeType !== 1) continue;
      if (child.localName === 'refsect1' && (!role || child.getAttribute('role') === role)) sections.push(child);
      else scan(child);
    }
  };
  scan(root);
  return sections;
}

// 解析函数页里的 xi:include：裸名 ID、id(...)/refsect1[@role=...]（可带 /*）、
// 以及 id(...)/refsect1[...]//db:varlistentry[term/parameter=text()] 定位单个参数项。
export function resolveIncludes(doc, idIndex) {
  let resolved = 0;
  const includes = [];
  const walk = node => {
    for (let child = node.firstChild; child; child = child.nextSibling) {
      if (child.nodeType !== 1) continue;
      if (child.nodeName === 'xi:include' || child.localName === 'include') includes.push(child);
      else walk(child);
    }
  };
  walk(doc.documentElement ?? doc);
  for (const inc of includes) {
    const rawPointer = inc.getAttribute('xpointer') ?? '';
    const xpointer = rawPointer.match(XPOINTER_CALL)?.[1] ?? rawPointer;
    let target = null;
    const predicate = xpointer.match(ID_PREDICATE);
    const positional = predicate ?? xpointer.match(ID_POSITIONAL);
    const descendant = positional ?? xpointer.match(ID_DESCENDANT);
    const refsect = descendant ?? xpointer.match(ID_REFSECT);
    if (predicate) {
      const root = idIndex.get(predicate[1]);
      const section = root && findSections(root, predicate[2])[0];
      if (section) {
        const [, , , elem, sub, sub2, valNested, valDirect] = predicate;
        const wanted = valNested ?? valDirect;
        const found = [];
        const scan = node => {
          for (let child = node.firstChild; child; child = child.nextSibling) {
            if (child.nodeType !== 1) continue;
            if (child.localName === elem) {
              const branch = findFirst(child, sub);
              const text = (sub2 ? findFirst(branch, sub2) : branch)?.textContent ?? '';
              if (text.trim() === wanted) found.push(child);
            } else scan(child);
          }
        };
        scan(section);
        target = found;
      }
    } else if (positional) {
      const root = idIndex.get(positional[1]);
      const section = root && findSections(root, positional[2])[0];
      if (section) {
        const found = [];
        const scan = node => {
          for (let child = node.firstChild; child; child = child.nextSibling) {
            if (child.nodeType !== 1) continue;
            if (child.localName === positional[3]) found.push(child);
            else scan(child);
          }
        };
        scan(section);
        const nth = Number(positional[4]) - 1;
        target = nth >= 0 && nth < found.length ? [found[nth]] : [];
      }
    } else if (descendant) {
      const root = idIndex.get(descendant[1]);
      const section = root && findSections(root, descendant[2])[0];
      if (section) {
        const found = [];
        const scan = node => {
          for (let child = node.firstChild; child; child = child.nextSibling) {
            if (child.nodeType !== 1) continue;
            if (child.localName === descendant[3]) found.push(child);
            else scan(child);
          }
        };
        scan(section);
        target = found;
      }
    } else if (refsect) {
      const root = idIndex.get(refsect[1]);
      const sections = root ? findSections(root, refsect[2]) : [];
      target = sections.flatMap(section => {
        if (refsect[3] !== '/*') return [section];
        const kids = [];
        for (let child = section.firstChild; child; child = child.nextSibling) {
          if (child.nodeType === 1) kids.push(child);
        }
        return kids;
      });
    } else if (BARE_ID.test(xpointer) && idIndex.has(xpointer)) {
      target = [idIndex.get(xpointer)];
    }
    if (!target?.length) throw new Error(`无法解析 xi:include：${rawPointer}`);
    const parent = inc.parentNode;
    for (const node of target) {
      parent.insertBefore(node.cloneNode(true), inc);
      resolved += 1;
    }
    parent.removeChild(inc);
  }
  return resolved;
}

function escapeText(value) {
  return value
    .replace(/([\\`*_[\]<>])/g, '\\$1')
    .replace(/!(\\?\[)/g, '\\!$1');
}

function collapse(value) {
  return value.replace(/[\t\r\n]+/g, ' ').replace(/ {2,}/g, ' ');
}

function code(text) {
  const clean = text.trim();
  const fence = clean.includes('`') ? '``' : '`';
  return `${fence}${clean}${fence}`;
}

function manualUrl(linkend, base = MANUAL_ZH) {
  return `${base}/${linkend}.php`;
}

function inline(node, ctx = {}) {
  let out = '';
  for (let child = node.firstChild; child; child = child.nextSibling) {
    if (child.nodeType === 3) { out += escapeText(collapse(child.data)); continue; }
    if (child.nodeType !== 1) continue;
    const name = child.localName ?? child.nodeName;
    if (name === 'br') { out += '\n'; continue; }
    if (name === 'link' || name === 'a') {
      const linkend = child.getAttribute('linkend');
      const href = child.getAttribute('xlink:href') ?? child.getAttribute('href');
      const text = inline(child, ctx);
      const base = ctx.manual ?? MANUAL_ZH;
      if (linkend) out += `[${text}](${manualUrl(linkend, base)})`;
      else if (href?.startsWith(`${MANUAL_ZH}/`) || href?.startsWith(`${MANUAL_EN}/`)) out += `[${text}](${href})`;
      else out += text;
      continue;
    }
    if (name === 'xref') {
      const linkend = child.getAttribute('linkend');
      const text = inline(child, ctx) || (linkend ? linkend.split('.').pop() : '');
      out += linkend ? `[${text}](${manualUrl(linkend, ctx.manual ?? MANUAL_ZH)})` : text;
      continue;
    }
    if (name === 'type' && child.getAttribute('class') === 'union') {
      const parts = [];
      for (let t = child.firstChild; t; t = t.nextSibling) {
        if (t.nodeType === 1) parts.push(inline(t, ctx).trim());
      }
      out += code(parts.filter(Boolean).join('|'));
      continue;
    }
    if (CODE_TAGS.has(name)) {
      out += code(child.textContent ?? '');
      continue;
    }
    if (name === 'replaceable' || name === 'emphasis') {
      out += `*${inline(child, ctx).trim()}*`;
      continue;
    }
    out += inline(child, ctx);
  }
  return out;
}

function codeFence(language, text) {
  const body = text.replace(/^\s*\n/, '').replace(/\n\s*$/, '');
  const fence = '`'.repeat(Math.max(3, ...[...body.matchAll(/`+/g)].map(m => m[0].length + 1)));
  return `${fence}${language}\n${body}\n${fence}`;
}

function blocks(node, ctx = {}) {
  const out = [];
  for (let child = node.firstChild; child; child = child.nextSibling) {
    if (child.nodeType === 3) continue;
    if (child.nodeType !== 1) continue;
    out.push(...block(child, ctx));
  }
  return out;
}

export { blocks };

function block(node, ctx = {}) {
  const name = node.localName ?? node.nodeName;
  if (name === 'title') {
    const text = inline(node, ctx).trim();
    return text ? [`**${text}**`] : [];
  }
  if (name === 'para' || name === 'simpara' || name === 'formalpara') {
    let hasBlock = false;
    for (let child = node.firstChild; child; child = child.nextSibling) {
      if (child.nodeType === 1 && BLOCK_TAGS.has(child.localName ?? child.nodeName)) { hasBlock = true; break; }
    }
    if (!hasBlock) {
      const text = inline(node, ctx).trim();
      return text ? [text] : [];
    }
    // para 内混有块级内容（变量表、示例、注释等）：按块拆开渲染。
    const out = [];
    let run = [];
    const flush = () => {
      if (!run.length) return;
      const span = node.ownerDocument.createElement('span');
      for (const n of run) span.appendChild(n.cloneNode(true));
      const text = inline(span, ctx).trim();
      if (text) out.push(text);
      run = [];
    };
    for (let child = node.firstChild; child; child = child.nextSibling) {
      if (child.nodeType === 1 && BLOCK_TAGS.has(child.localName ?? child.nodeName)) {
        flush();
        out.push(...block(child, ctx));
      } else if (child.nodeType === 1 || child.nodeType === 3) {
        run.push(child);
      }
    }
    flush();
    return out;
  }
  if (name === 'programlisting') return [codeFence(node.getAttribute('role') === 'php' ? 'php' : '', node.textContent ?? '')];
  if (name === 'screen') return [codeFence('', node.textContent ?? '')];
  if (name === 'note' || name === 'warning' || name === 'caution' || name === 'tip' || name === 'important') {
    const label = NOTE_LABELS[name];
    const inner = blocks(node, ctx);
    if (!inner.length) return [];
    const [first, ...rest] = inner;
    return [`> **${label}**：${first}`, ...rest.map(line => `> ${line}`)];
  }
  if (name === 'itemizedlist' || name === 'orderedlist') {
    const marker = name === 'itemizedlist' ? '-' : '1.';
    const lines = [];
    for (let item = node.firstChild; item; item = item.nextSibling) {
      if (item.nodeType === 1 && item.localName === 'listitem') {
        const inner = blocks(item, ctx);
        if (!inner.length) continue;
        const [first, ...rest] = inner;
        lines.push([`${marker} ${first}`, ...rest.map(line => `  ${line}`)].join('\n'));
      }
    }
    return lines;
  }
  if (name === 'simplelist') {
    const members = [];
    for (let item = node.firstChild; item; item = item.nextSibling) {
      if (item.nodeType === 1 && item.localName === 'member') {
        const text = ctx.seealso ? seealsoMember(item, ctx.manual ?? MANUAL_ZH) : inline(item, ctx).trim();
        if (text) members.push(text);
      }
    }
    if (!members.length) return [];
    return [ctx.seealso ? members.map(m => `- ${m}`).join('\n') : members.join(' · ')];
  }
  if (name === 'variablelist') {
    const entries = [];
    for (let entry = node.firstChild; entry; entry = entry.nextSibling) {
      if (entry.nodeType !== 1 || entry.localName !== 'varlistentry') continue;
      let term = '';
      const body = [];
      for (let part = entry.firstChild; part; part = part.nextSibling) {
        if (part.nodeType !== 1) continue;
        if (part.localName === 'term') term = inline(part, ctx).trim();
        else body.push(...blocks(part, ctx));
      }
      if (!term && !body.length) continue;
      const [first, ...rest] = body;
      const head = first === undefined ? `- ${term}` : `- ${term}：${first}`.replace(/：\s*$/, '');
      entries.push([head, ...rest.map(line => `  ${line}`)].join('\n'));
    }
    return entries;
  }
  if (name === 'example' || name === 'informalexample') return blocks(node, ctx);
  if (name === 'mediaobject' || name === 'imageobject' || name === 'imagedata') return [];
  if (name === 'xi:include') return [];
  const inner = blocks(node, ctx);
  return inner.length ? inner : [];
}

function seealsoMember(member, base) {
  for (let child = member.firstChild; child; child = child.nextSibling) {
    if (child.nodeType === 1 && child.localName === 'function') {
      const name = (child.textContent ?? '').trim();
      return `[${code(name)}](${manualUrl(`function.${name.replaceAll('_', '-')}`, base)})`;
    }
    if (child.nodeType === 1 && child.localName === 'link') {
      const linkend = child.getAttribute('linkend');
      const text = inline(child, { manual: base }).trim();
      return linkend ? `[${text}](${manualUrl(linkend, base)})` : text;
    }
  }
  return inline(member, { manual: base }).trim();
}

function renderSynopsis(syn) {
  let name = '';
  const params = [];
  const chips = [];
  let returnType = '';
  const typeOf = node => {
    if (node.getAttribute?.('class') === 'union') {
      const parts = [];
      for (let t = node.firstChild; t; t = t.nextSibling) {
        if (t.nodeType === 1) {
          const part = typeOf(t);
          if (part) parts.push(part);
        }
      }
      return parts.join('|');
    }
    return (node.textContent ?? '').trim();
  };
  for (let child = syn.firstChild; child; child = child.nextSibling) {
    if (child.nodeType !== 1) continue;
    const tag = child.localName ?? child.nodeName;
    if (tag === 'methodname') name = (child.textContent ?? '').trim();
    else if (tag === 'type' && !name) returnType = typeOf(child);
    else if (tag === 'void' && !name) returnType = 'void';
    else if (tag === 'methodparam') {
      const optional = child.getAttribute('choice') === 'opt';
      let type = '';
      let param = '';
      let initial = '';
      for (let part = child.firstChild; part; part = part.nextSibling) {
        if (part.nodeType !== 1) continue;
        const ptag = part.localName ?? part.nodeName;
        if (ptag === 'type') type = typeOf(part);
        else if (ptag === 'parameter' || ptag === 'replaceable') param = (part.textContent ?? '').trim();
        else if (ptag === 'initializer') initial = (part.textContent ?? '').trim();
      }
      const pieces = [];
      if (type) pieces.push(type);
      pieces.push(param ? `$${param}` : '_');
      let rendered = pieces.join(' ');
      if (initial) rendered += ` = ${initial}`;
      else if (optional) rendered += ' = null';
      params.push(rendered);
      chips.push([type, param ? `$${param}` : '_'].filter(Boolean).join(' '));
    } else if (tag === 'varargs') {
      params.push('...');
      chips.push('...');
    }
  }
  // 声明式签名（带 function 关键字），围栏内以 <?php 开头才能触发 PHP 语法高亮。
  const signature = returnType
    ? `function ${name}(${params.join(', ')}): ${returnType}`
    : `function ${name}(${params.join(', ')})`;
  return { signature, chips };
}

/// 中文别名卡：doc-en 的 alias 页在官网上只显示「别名 X」壳 + 共享句式，
/// 插件此前原样落英文全文，用户会误以为「官网已译、插件没译」（0.5.20 审计 P1）。
export function renderAliasCard(name, target) {
  const id = `function.${name.replaceAll('_', '-')}`;
  return {
    name: name.toLowerCase(),
    title: `\`${target}\` 的别名`,
    markdown: [
      '---',
      `**\`${target}\` 的别名**`,
      '### 说明',
      `此函数是该函数的别名：\`${target}\`。`,
      `[${MANUAL_LABELS.zh}](${manualUrl(id, MANUAL_ZH)})`,
    ].join('\n\n'),
  };
}

export function renderEntry(doc, { language = 'zh' } = {}) {
  const manual = language === 'en' ? MANUAL_EN : MANUAL_ZH;
  const ctx = { manual };
  const root = doc.documentElement ?? doc;
  const refentry = root.localName === 'refentry' ? root : findFirst(root, 'refentry');
  if (!refentry) throw new Error('缺少 refentry');
  const namediv = findFirst(refentry, 'refnamediv');
  const refname = namediv ? (findFirst(namediv, 'refname')?.textContent ?? '').trim() : '';
  const purpose = namediv ? inline(findFirst(namediv, 'refpurpose') ?? namediv).trim() : '';
  if (!refname) throw new Error('缺少 refname');

  const sections = [];
  const collect = node => {
    for (let child = node.firstChild; child; child = child.nextSibling) {
      if (child.nodeType !== 1) continue;
      if (child.localName === 'refsect1') sections.push(child);
      else collect(child);
    }
  };
  collect(refentry);

  const synopsis = findFirst(refentry, 'methodsynopsis');
  const rendered = synopsis ? renderSynopsis(synopsis) : { signature: '', chips: [] };

  const parts = [];
  if (rendered.signature) parts.push(codeFence('php', `<?php\n${rendered.signature} {}`));
  parts.push('---');
  if (purpose) parts.push(`**${purpose}**`);
  if (rendered.chips.length) {
    parts.push(`参数：${rendered.chips.map(chip => code(chip)).join(' · ')}`);
  }

  for (const role of SECTION_ORDER) {
    for (const section of sections.filter(s => s.getAttribute('role') === role)) {
      const title = findFirst(section, 'title')?.textContent?.trim() || SECTION_FALLBACK[role];
      const lines = [];
      for (let child = section.firstChild; child; child = child.nextSibling) {
        if (child.nodeType !== 1 || (child.localName ?? child.nodeName) === 'title') continue;
        lines.push(...block(child, { seealso: role === 'seealso', manual }));
      }
      if (!lines.length) continue;
      parts.push(`### ${title}`, lines.join('\n\n'));
    }
  }

  const id = refentry.getAttribute('xml:id') ?? `function.${refname.replaceAll('_', '-')}`;
  parts.push(`[${MANUAL_LABELS[language]}](${manualUrl(id, manual)})`);
  return { name: refname.toLowerCase(), title: purpose, markdown: parts.join('\n\n') };
}

function findFirst(node, localName) {
  if (!node) return null;
  for (let child = node.firstChild; child; child = child.nextSibling) {
    if (child.nodeType === 1) {
      if ((child.localName ?? child.nodeName) === localName) return child;
      const found = findFirst(child, localName);
      if (found) return found;
    }
  }
  return null;
}

/// 渲染 constants.xml 里的单个常量条目（varlistentry）。
export function renderConstant(entry, { language = 'zh', pageId } = {}) {
  const manual = language === 'en' ? MANUAL_EN : MANUAL_ZH;
  const term = findFirst(entry, 'term');
  const name = term ? (findFirst(term, 'constant')?.textContent ?? '').trim() : '';
  if (!name) return null;
  const type = term ? (findFirst(term, 'type')?.textContent ?? '').trim() : '';
  const listitem = findFirst(entry, 'listitem');
  const body = listitem ? blocks(listitem, { manual }).join('\n\n') : '';
  const parts = [codeFence('php', `<?php\nconst ${name};`), '---'];
  parts.push(`**${code(name)}**${type ? ` · ${code(type)}` : ''}`);
  if (body) parts.push(body);
  const anchor = entry.getAttribute('xml:id');
  const link = anchor ? `${manualUrl(pageId, manual)}#${anchor}` : manualUrl(pageId, manual);
  parts.push(`[${MANUAL_LABELS[language]}](${link})`);
  return { name, markdown: parts.join('\n\n') };
}

import zlib from 'node:zlib';

// 生成压缩表：48KB 原文块 → raw-deflate，条目记录 (块号, 块内起, 块内止)。
// 实测 48KB 分块压缩率 ~21%（逐条仅 59%）：wasm 数据段 6.1MB → 1.3MB，
// 激活/重启实例化与线性内存同步受益（0.5.27）。返回 { rs, blob }。
export function rustZTable(rows, symbol, blobName) {
  const BLOCK = 48 * 1024;
  const blocks = [];
  const index = [];
  let acc = Buffer.alloc(0);
  const flush = () => {
    if (acc.length === 0) return;
    blocks.push(zlib.deflateRawSync(acc, { level: 6 }));
    acc = Buffer.alloc(0);
  };
  for (const [name, markdown] of rows) {
    const bytes = Buffer.from(markdown.replaceAll('\r', ''), 'utf8');
    const start = acc.length;
    acc = Buffer.concat([acc, bytes]);
    index.push([name, blocks.length, start, acc.length]);
    if (acc.length >= BLOCK) flush();
  }
  flush();
  const lens = blocks.map(b => b.length);
  const header = Buffer.alloc(4 + 4 * lens.length);
  header.writeUInt32LE(lens.length, 0);
  lens.forEach((l, i) => header.writeUInt32LE(l, 4 + 4 * i));
  const blob = Buffer.concat([header, ...blocks]);
  const lines = index.map(([n, b, st, en]) => `    (${JSON.stringify(n)}, ${b}, ${st}, ${en}),`);
  const rs = '// 自动生成，请勿手工编辑。数据来源与许可见 NOTICE.md。\n'
    + `// 压缩块见 ${blobName}（48KB 原文块 raw-deflate；查找时按块解压一次、块内切片）。\n`
    + `pub(crate) static ${symbol}: &[(&str, u32, u32, u32)] = &[\n` + lines.join('\n') + '\n];\n';
  return { rs, blob };
}

// 生成 Rust 静态表；动态围栏避免文档内容提前闭合原始字符串。
export function rustTable(rows, symbol = 'DOCUMENTS') {
  const raw = value => {
    let hashes = '#';
    while (value.includes(`"${hashes}`)) hashes += '#';
    return `r${hashes}"${value.replaceAll('\r', '')}"${hashes}`;
  };
  const lines = rows.map(([name, markdown]) => `    (${JSON.stringify(name)}, ${raw(markdown)}),`);
  return '// 自动生成，请勿手工编辑。数据来源与许可见 NOTICE.md。\n'
    + `pub(crate) static ${symbol}: &[(&str, &str)] = &[\n` + lines.join('\n') + '\n];\n';
}
