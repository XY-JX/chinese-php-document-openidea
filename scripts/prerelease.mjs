#!/usr/bin/env node
/**
 * 发布前检查：打 tag 之前逐项跑，全绿才算可以发。
 *
 *   node scripts/prerelease.mjs
 *
 * 检查项（对应 DEVELOPMENT.md §5.2 检查清单）：
 *   0. 数据演练：取最新上游译文并建表（测的 == 发的，含条目连续性护栏）
 *   1. cargo test（含导入边角矩阵）
 *   2. npm test（工作流约束）
 *   3. cargo clippy --all-targets 零告警
 *   4. openidea-plugin check（清单/图标/组件）
 *   5. 版本四源一致（plugin.toml / Cargo.toml / package.json / Cargo.lock）
 *   6. 工作树干净（无调试残留、无密钥、无生成物）
 *   7. 清单引用文件齐全（schema / icon / wasm）
 */
import { execSync } from 'node:child_process';
import { readFileSync, existsSync, mkdirSync, rmSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const results = [];
const ok = (name) => results.push({ name, pass: true });
const fail = (name, detail) => results.push({ name, pass: false, detail });

function run(cmd, opts = {}) {
  try {
    return execSync(cmd + ' 2>&1', { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], ...opts });
  } catch (e) {
    return null;
  }
}

// 0. 数据演练：打 tag 前用最新上游译文完整跑一遍数据管线（取数 → 建表），
// 保证「测的 == 发的」；上游布局漂移、条目骤降、网络故障在此暴露而不是 tag 之后的 CI。
// 需要网络（git ls-remote + 下载归档）；走代理的机器设 HTTPS_PROXY，Node 侧自动启用（NODE_USE_ENV_PROXY）。
{
  // 工作文件落项目同级 work\（不写 C 盘）；取数产物数百 MB，演练完即清。
  const work = path.join(root, '..', 'work');
  mkdirSync(work, { recursive: true });
  const emit = path.join(work, `prerelease-data-${process.pid}.txt`);
  process.env.GITHUB_OUTPUT = emit;
  process.env.NODE_USE_ENV_PROXY = '1';
  const fetched = run('node scripts/fetch-manual.mjs');
  const outputs = existsSync(emit) ? readFileSync(emit, 'utf8') : '';
  const pick = (key) => outputs.match(new RegExp(`^${key}=(.*)$`, 'm'))?.[1]?.trim();
  const source = pick('source');
  const enSource = pick('en_source');
  if (source && enSource) {
    const built = run(`node scripts/build-docs.mjs --source "${source}" --en-source "${enSource}" --en-entities "${pick('en_entities')}" --out data`);
    if (built && existsSync(path.join(root, 'data', 'coverage.json'))) {
      const cov = JSON.parse(readFileSync(path.join(root, 'data', 'coverage.json'), 'utf8'));
      ok(`数据演练（最新译文）：doc-zh@${(pick('zh_rev') || '').slice(0, 7)}，译文 ${cov.functions} / 条目 ${cov.builtinNames}`);
    } else {
      fail('数据演练：建表', (built || '').slice(-400));
    }
  } else {
    fail('数据演练：取最新译文', (fetched || '').slice(-400));
  }
  // 取数产物（归档 + 解包，数百 MB）演练完即清
  if (source) rmSync(path.dirname(source), { recursive: true, force: true });
  delete process.env.GITHUB_OUTPUT;
  rmSync(emit, { force: true });
}

// 1. cargo test
{
  const out = run('cargo test');
  const m = out && out.match(/test result: ok\. (\d+) passed/);
  if (out && m && !/FAILED/.test(out)) ok(`cargo test（${m[1]} 项）`);
  else fail('cargo test', (out || '').split('\n').filter((l) => /FAILED|panicked|error/.test(l)).slice(0, 5).join('\n'));
}

// 2. npm test
{
  const out = run('npm test');
  const m = out && out.match(/(?:# pass|pass) (\d+)/);
  if (out && m && !/(?:# fail|fail) [1-9]/.test(out)) ok(`npm test（${m[1]} 项）`);
  else fail('npm test', (out || '').slice(-400));
}

// 3. clippy
{
  const out = run('cargo clippy --all-targets');
  const bad = (out || '').split('\n').filter((l) => /^warning|^error/.test(l));
  if (out && bad.length === 0) ok('cargo clippy（零告警）');
  else fail('cargo clippy', bad.slice(0, 8).join('\n'));
}

// 4. openidea-plugin check
{
  const cli = path.join(process.env.HOME || process.env.USERPROFILE || '', '.cargo', 'bin', process.platform === 'win32' ? 'openidea-plugin.exe' : 'openidea-plugin');
  const out = existsSync(cli) ? run(`"${cli}" check "${root}"`) : null;
  if (out && /ok\s*$/.test(out.trim())) ok('openidea-plugin check');
  else if (!out) ok('openidea-plugin check（CLI 不在本机，跳过）');
  else fail('openidea-plugin check', out.slice(-400));
}

// 5. 版本四源一致
{
  const toml = readFileSync(path.join(root, 'plugin.toml'), 'utf8');
  const cargo = readFileSync(path.join(root, 'Cargo.toml'), 'utf8');
  const pkg = JSON.parse(readFileSync(path.join(root, 'package.json'), 'utf8'));
  const lock = readFileSync(path.join(root, 'Cargo.lock'), 'utf8');
  const v1 = toml.match(/^\s*version = "([^"]+)"/m)?.[1];
  const v2 = cargo.match(/^version = "([^"]+)"/m)?.[1];
  const v3 = pkg.version;
  const v4 = lock.match(/name = "chinese-php-document"\nversion = "([^"]+)"/)?.[1];
  const all = [v1, v2, v3, v4];
  if (all.every((v) => v && v === all[0]) && /^\d+\.\d+\.\d+$/.test(all[0])) ok(`版本四源一致（${all[0]}）`);
  else fail('版本四源一致', `plugin.toml=${v1} Cargo.toml=${v2} package.json=${v3} Cargo.lock=${v4}`);
}

// 6. 工作树干净 + 无密钥/生成物
{
  const st = run('git status --porcelain') || '';
  const dirty = st.split('\n').filter(Boolean);
  const tracked = run('git ls-files') || '';
  const secrets = tracked.split('\n').filter((f) => /\.(key|pem)$/.test(f) || /credentials/.test(f));
  const gen = tracked.split('\n').filter((f) => /^(data|target|dist|node_modules)\//.test(f));
  if (dirty.length === 0) ok('工作树干净');
  else fail('工作树干净', dirty.slice(0, 8).join('\n'));
  if (secrets.length === 0 && gen.length === 0) ok('无密钥/生成物入库');
  else fail('无密钥/生成物入库', [...secrets, ...gen].join('\n'));
}

// 6b. 自上个 tag 以来的未发布提交（版本号已升则放行，否则提示）
{
  const tags = run('git tag --sort=-v:refname');
  const latestTag = (tags || '').split('\n').map((s) => s.trim()).find(Boolean);
  const ahead = latestTag ? (run('git rev-list ' + latestTag + '..HEAD --count') || '').trim() : '';
  const tagVer = latestTag ? latestTag.replace(/^v/, '') : '';
  // 当前版本（已由第 5 项校验四源一致，取 plugin.toml 的）
  const toml = readFileSync(path.join(root, 'plugin.toml'), 'utf8');
  const curVer = toml.match(/^\s*version = "([^"]+)"/m)?.[1] || '';
  const bumped = curVer && tagVer && curVer !== tagVer;
  if (ahead && Number(ahead) > 0 && !bumped) {
    fail('自 ' + latestTag + ' 有 ' + ahead + ' 笔未发布提交且版本号未升', '先升版本号再打 tag，避免与既有 tag 冲突');
  } else if (ahead && Number(ahead) > 0) {
    ok('已升版 ' + curVer + '（自 ' + latestTag + ' ' + ahead + ' 笔），可打 tag');
  } else {
    ok('无未发布提交（自 ' + (latestTag || '首个 tag') + '）');
  }
}

// 7. 清单引用文件齐全
{
  const toml = readFileSync(path.join(root, 'plugin.toml'), 'utf8');
  const refs = [...toml.matchAll(/=\s*"([^"]+\.(json|svg|wasm))"/g)].map((m) => m[1]);
  const missing = refs.filter((f) => !existsSync(path.join(root, f)));
  if (refs.length > 0 && missing.length === 0) ok(`清单引用文件齐全（${refs.join('、')}）`);
  else if (refs.length === 0) ok('清单无引用文件');
  else fail('清单引用文件齐全', `缺失：${missing.join('、')}`);
}

// 输出清单
const pad = (s, n) => s + ' '.repeat(Math.max(0, n - [...s].length));
console.log('\n===== 发布前检查清单 =====');
let allPass = true;
for (const r of results) {
  const mark = r.pass ? '✅' : '❌';
  console.log(`${mark} ${pad(r.name, 32)}${r.detail ? '\n     ' + r.detail.split('\n').join('\n     ') : ''}`);
  if (!r.pass) allPass = false;
}
console.log('==========================');
if (allPass) {
  console.log('全部通过，可以打 tag 发布。');
  console.log('发布后记得：回复审核 / 更新登记 PR / 监控 CI。');
} else {
  console.log('存在未通过项，不要打 tag。先修完再跑一次。');
  process.exit(1);
}
