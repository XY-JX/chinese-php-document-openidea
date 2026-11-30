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
    entries.push({
      name: name.toLowerCase(),
      markdown: `${fence}php\n${declaration}\n${fence}\n\n${description}\n\n[PHP 官方中文手册](${manual})`,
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

export function buildIndex(entries) {
  const index = Object.create(null);
  for (const row of [...entries].sort((a, b) => {
    const left = a.name.toLowerCase();
    const right = b.name.toLowerCase();
    return left < right ? -1 : left > right ? 1 : 0;
  })) {
    const name = row.name.toLowerCase();
    if (!/^[a-z_][a-z0-9_]*$/.test(name) || ['__proto__', 'constructor', 'prototype'].includes(name)) {
      throw new Error(`不安全的函数名称：${name}`);
    }
    if (Object.hasOwn(index, name)) throw new Error(`重复函数：${name}（${row.source}）`);
    index[name] = { markdown: row.markdown, source: row.source };
  }
  return index;
}
