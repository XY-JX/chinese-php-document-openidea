import { appendFile, readFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const stableVersion = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;

// 仅读取本项目约定的显式 version 字段，不将依赖或其他节的版本混进来。
function tomlVersion(source, section, filename) {
  let current = '';
  const versions = [];
  for (const line of source.split(/\r?\n/)) {
    const header = line.match(/^\s*\[(.+)\]\s*(?:#.*)?$/);
    if (header) { current = header[1]; continue; }
    if (current !== section || !/^\s*version\s*=/.test(line)) continue;
    const value = line.match(/^\s*version\s*=\s*(?:"([^"]*)"|'([^']*)')\s*(?:#.*)?$/);
    if (!value) throw new Error(`${filename} 的 version 必须是显式字符串`);
    versions.push(value[1] ?? value[2]);
  }
  if (!versions.length) throw new Error(`${filename} 缺少 version`);
  if (versions.length !== 1) throw new Error(`${filename} 存在重复 version`);
  return versions[0];
}

function jsonVersion(source) {
  const value = JSON.parse(source);
  if (!value || Array.isArray(value) || typeof value !== 'object') throw new Error('package.json 必须是对象');
  let depth = 0;
  let count = 0;
  for (let i = 0; i < source.length; i++) {
    const ch = source[i];
    if (ch === '"') {
      const begin = i++;
      while (i < source.length && source[i] !== '"') {
        i += source[i] === '\\' ? 2 : 1;
      }
      if (depth === 1 && JSON.parse(source.slice(begin, i + 1)) === 'version'
          && /^\s*:/.test(source.slice(i + 1))) count++;
    } else if (ch === '{' || ch === '[') depth++;
    else if (ch === '}' || ch === ']') depth--;
  }
  if (!count) throw new Error('package.json 缺少根 version');
  if (count !== 1) throw new Error('package.json 存在重复根 version');
  return value.version;
}

// 锁文件里根包（唯一没有 source 行的 [[package]]）的 version；
// 版本变更后必须重新生成并提交 Cargo.lock，否则 --locked 构建会失败。
function lockRootVersion(source) {
  const versions = [];
  for (const block of source.split(/\[\[package\]\]/).slice(1)) {
    if (/^\s*source\s*=/m.test(block)) continue;
    const value = block.match(/^\s*version\s*=\s*"([^"]*)"\s*$/m);
    if (value) versions.push(value[1]);
  }
  if (versions.length !== 1) throw new Error('Cargo.lock 缺少唯一的根包版本');
  return versions[0];
}

export function validateReleaseVersion({ pluginToml, cargoToml, packageJson, cargoLock, tag }) {
  const versions = [tomlVersion(pluginToml, '', 'plugin.toml'), tomlVersion(cargoToml, 'package', 'Cargo.toml'),
    jsonVersion(packageJson), lockRootVersion(cargoLock ?? '')];
  if (versions.some(version => typeof version !== 'string' || !stableVersion.test(version))) {
    throw new Error('只接受无前导零的正式版本 MAJOR.MINOR.PATCH');
  }
  if (!versions.every(version => version === versions[0])) {
    throw new Error(`四个版本源不一致：${versions.join(' / ')}（含 Cargo.lock 根包）`);
  }
  const version = versions[0];
  if (tag !== undefined && tag !== `v${version}`) {
    throw new Error(`tag 必须是 v${version}，不能与插件版本不一致`);
  }
  return version;
}

async function main() {
  const event = process.env.GITHUB_EVENT_NAME ?? 'workflow_dispatch';
  if (event !== 'workflow_dispatch' && !(event === 'push' && process.env.GITHUB_REF_TYPE === 'tag')) {
    throw new Error('只接受手动构建或版本 tag push');
  }
  const [pluginToml, cargoToml, packageJson, cargoLock] = await Promise.all(
    ['plugin.toml', 'Cargo.toml', 'package.json', 'Cargo.lock'].map(filename => readFile(filename, 'utf8')),
  );
  const version = validateReleaseVersion({ pluginToml, cargoToml, packageJson, cargoLock,
    tag: event === 'push' ? process.env.GITHUB_REF_NAME ?? '' : undefined });
  if (process.env.GITHUB_OUTPUT) await appendFile(process.env.GITHUB_OUTPUT, `version=${version}\n`);
  console.log(`版本校验通过：${version}`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch(error => { console.error(error.message); process.exitCode = 1; });
}
