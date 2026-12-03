import PhpParser from 'php-parser';
import TurndownService from 'turndown';

const converter = new TurndownService({ headingStyle: 'atx', codeBlockStyle: 'fenced' });
converter.addRule('discard-unsafe-elements', {
  filter: ['script', 'style', 'img', 'iframe', 'object', 'embed', 'svg', 'form', 'input', 'video', 'audio'],
  replacement: () => '',
});
converter.addRule('official-manual-links', {
  filter: 'a',
  replacement(content, node) {
    try {
      const url = new URL(node.getAttribute('href'));
      if (url.protocol === 'https:' && ['php.net', 'www.php.net'].includes(url.hostname)
          && !url.username && !url.password && !url.port
          && url.pathname.startsWith('/manual/')) {
        // 防止 URL 中的括号或空白结束 Markdown 链接。
        const target = url.href.replace(/[()]/g, c => c === '(' ? '%28' : '%29');
        return `[${content}](${target})`;
      }
    } catch { /* 不输出相对链接、伪协议及损坏的链接。 */ }
    return content;
  },
});
converter.addRule('legacy-phpcode', {
  filter: node => /(?:^|\s)phpcode(?:\s|$)/.test(node.getAttribute?.('class') ?? ''),
  replacement(_content, node) {
    const text = current => {
      if (current.nodeType === 3) return current.nodeValue;
      if (current.nodeName === 'BR') return '\n';
      if (['SCRIPT', 'STYLE'].includes(current.nodeName)) return '';
      return Array.from(current.childNodes ?? []).map(text).join('');
    };
    const code = text(node).replaceAll(' ', ' ').trim();
    const fence = '`'.repeat(Math.max(3, ...[...code.matchAll(/`+/g)].map(m => m[0].length + 1)));
    return `\n\n${fence}php\n${code}\n${fence}\n\n`;
  },
});
const escape = converter.escape.bind(converter);
converter.escape = value => escape(value).replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/!/g, '\\!');

export function toMarkdown(html) {
  return converter.turndown(html).replace(/\n{3,}/g, '\n\n').trim();
}

function cleanComment(value) {
  return value.replace(/^\/\*\*?/, '').replace(/\*\/$/, '')
    .split(/\r?\n/).map(line => line.replace(/^\s*\* ?/, '')).join('\n').trim();
}

const CJK = /[㐀-鿿]/u;
const stripEscapes = value => value.replace(/\\(.)/g, '$1');

// 汉化优先排版：中文标题置顶，英文身份信息（名称、版本、@标签）沉入页脚，界面文案标签转为中文。
export function preferChineseLayout(name, description) {
  const lower = name.toLowerCase();
  const isName = value => stripEscapes(value.trim()).toLowerCase() === lower;
  const lines = description.split('\n');
  let title = null;
  const identity = [];
  let start = 0;
  // 顶部身份块只识别：`# 名称`、`(PHP …)` 版本行、`名称 — 中文标题`。
  while (start < lines.length) {
    const line = lines[start];
    if (!line.trim()) { start += 1; continue; }
    const heading = line.match(/^#\s+(.+?)\s*$/);
    if (heading && isName(heading[1])) { start += 1; continue; }
    const verinfo = line.match(/^(\((?:PHP|PECL)\b[^)]*\))\s*$/);
    if (verinfo) { identity.push(verinfo[1]); start += 1; continue; }
    const purpose = line.match(/^(.+?)\s+[—–]\s+(\S.*)$/);
    if (purpose && isName(purpose[1]) && CJK.test(purpose[2])) {
      title = purpose[2].trim();
      start += 1;
      continue;
    }
    break;
  }
  const bodyLines = lines.slice(start);
  const tags = [];
  while (bodyLines.length) {
    const last = bodyLines[bodyLines.length - 1];
    if (!last.trim()) { bodyLines.pop(); continue; }
    const tag = last.match(/^(@\w+\b.*)$/);
    if (!tag) break;
    tags.unshift(tag[1].trim());
    bodyLines.pop();
  }
  let body = bodyLines.join('\n').replace(/^\s+|\s+$/g, '');
  // 手册类别脚注（如“JSON 函数”）仅在完整手册条目末尾出现。
  if (body.includes('### ')) {
    const trimmed = body.replace(/(?:\r?\n[ \t]*)+$/, '');
    const cut = trimmed.lastIndexOf('\n');
    if (/^.{1,12} 函数$/.test(trimmed.slice(cut + 1))) body = trimmed.slice(0, cut).replace(/\s+$/, '');
  }
  body = body
    .replace(/\bExample #(\d+)/g, '范例 #$1')
    .replace(/\*\*(Note|Warning)\*\*\s*:/g, (_m, word) => `**${word === 'Note' ? '注意' : '警告'}**：`)
    .replace(/(^|>\s+)(Note|Warning)\s*:/gm, (_m, prefix, word) => `${prefix}${word === 'Note' ? '注意' : '警告'}：`);
  return { title, body, identity: [...identity, ...tags] };
}

export function extractFunctions(source, sourcePath) {
  const parser = new PhpParser({
    parser: { extractDoc: true, suppressErrors: false, version: '8.0' },
    ast: { withPositions: true, withSource: true },
  });
  const ast = parser.parseCode(source, sourcePath);
  const nodes = ast.children.flatMap(node => {
    const namespace = Array.isArray(node.name) ? node.name.join('\\') : node.name;
    return node.kind === 'namespace' && !namespace ? node.children : [node];
  });
  const entries = [];
  for (const node of nodes) {
    if (node.kind !== 'function') continue;
    const comment = node.leadingComments?.filter(c => c.kind === 'commentblock' && c.value.startsWith('/**')).at(-1);
    if (!comment) continue;
    const name = node.name?.name;
    if (!name || !/^[a-z_][a-z0-9_]*$/i.test(name)) continue;
    const description = toMarkdown(cleanComment(comment.value));
    if (!/[㐀-鿿]/u.test(description)) continue;
    const declaration = source.slice(node.loc.start.offset, node.body?.loc.start.offset ?? node.loc.end.offset)
      .replace(/;\s*$/, '').trim();
    // 签名来自 PHP 文本；动态围栏不能被参数默认字符串中的反引号结束。
    const fence = '`'.repeat(Math.max(3, ...[...declaration.matchAll(/`+/g)].map(m => m[0].length + 1)));
    const manual = `https://www.php.net/manual/zh/function.${name.toLowerCase().replaceAll('_', '-')}.php`;
    const layout = preferChineseLayout(name, description);
    const sections = [];
    // 有汉化标题时优先展示汉语，再展示签名。
    if (layout.title) sections.push(`**${layout.title}**`);
    sections.push(`${fence}php\n${declaration}\n${fence}`);
    if (layout.body) sections.push(layout.body);
    if (layout.identity.length) {
      sections.push(`---\n\n\`${name.toLowerCase()}\` · ${layout.identity.join(' · ')}`);
    }
    sections.push(`[PHP 官方中文手册](${manual})`);
    entries.push({
      name: name.toLowerCase(),
      markdown: sections.join('\n\n'),
      source: sourcePath,
    });
  }
  return entries;
}

export function rustTable(index) {
  const raw = value => {
    let hashes = '#';
    while (value.includes(`"${hashes}`)) hashes += '#';
    // 保持可读且对连续引号和 # 的组合安全。
    return `r${hashes}"${value.replaceAll('\r', '')}"${hashes}`;
  };
  const rows = Object.entries(index).map(([name, row]) => `    (${JSON.stringify(name)}, ${raw(row.markdown)}),`);
  return '// 自动生成，请勿手工编辑。数据来源与许可见 NOTICE.md。\n'
    + 'pub(crate) static DOCUMENTS: &[(&str, &str)] = &[\n' + rows.join('\n') + '\n];\n';
}

// 仅登记固定 b1fc4033 数据中逐组核对过的重复来源；不是全局忽略重复。
const knownFunctionDuplicates = new Map([
  ['cli_get_process_title', ['standard/basic.php', 'standard/standard_9.php']],
  ['cli_set_process_title', ['standard/basic.php', 'standard/standard_9.php']],
  ['is_iterable', ['Core/Core.php', 'SPL/SPL.php']],
  ['socket_import_stream', ['sockets/sockets.php', 'standard/standard_8.php']],
  ['strtr', ['standard/_standard_manual.php', 'standard/standard_1.php']],
  ['cubrid_execute', ['cubrid/cubrid.php', 'cubrid/cubrid.php']],
  ['session_set_save_handler', ['session/session.php', 'session/session.php']],
  ['stream_context_set_option', ['standard/standard_6.php', 'standard/standard_6.php']],
]);
const compareText = (left, right) => left < right ? -1 : left > right ? 1 : 0;

export function buildIndex(entries, { onDuplicate = () => {} } = {}) {
  const index = Object.create(null);
  const groups = new Map();
  const ordered = [...entries].sort((a, b) => compareText(a.name.toLowerCase(), b.name.toLowerCase())
    || compareText(a.source, b.source) || compareText(a.markdown, b.markdown));
  for (const row of ordered) {
    const name = row.name.toLowerCase();
    if (!/^[a-z_][a-z0-9_]*$/.test(name) || ['__proto__', 'constructor', 'prototype'].includes(name)) {
      throw new Error(`不安全的函数名称：${name}`);
    }
    if (!groups.has(name)) groups.set(name, []);
    groups.get(name).push(row);
  }
  for (const [name, rows] of groups) {
    if (rows.length === 1) {
      index[name] = { markdown: rows[0].markdown, source: rows[0].source };
      continue;
    }
    const actual = rows.map(row => row.source);
    const expected = knownFunctionDuplicates.get(name)?.slice().sort();
    if (!expected || expected.length !== actual.length || expected.some((source, i) => source !== actual[i])) {
      throw new Error(`重复函数：${name}；来源或次数未登记：${actual.join('，')}`);
    }
    const sources = [...new Set(actual)];
    const unique = [...new Map(rows.map(row => [row.markdown, row])).values()];
    const markdown = unique.length === 1 ? unique[0].markdown
      : `以下保留同名函数在历史存根中的不同声明与文档，不代表 PHP 可以重复定义该函数。\n\n`
        + unique.map((row, i) => `### 历史变体 ${i + 1} · \`${row.source}\`\n\n${row.markdown}`).join('\n\n---\n\n');
    index[name] = { markdown, source: rows[0].source, sources, variants: rows.length };
    onDuplicate({ name, sources: [...sources], variants: rows.length });
  }
  return index;
}
