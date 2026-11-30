import assert from 'node:assert/strict';
import test from 'node:test';
import { isSafeDataPath } from '../scripts/data-path.mjs';

test('允许上游实际存在的带空格目录 Zend OPcache', () => {
  assert.equal(isSafeDataPath('Zend OPcache/OPcache.php'), true);
});

test('保留普通相对文件路径支持', () => {
  for (const value of ['Core/Core.php', 'standard/standard_4.php', 'some-dir/a.b.php']) {
    assert.equal(isSafeDataPath(value), true, value);
  }
});

test('拒绝目录穿越、绝对路径及空路径段', () => {
  for (const value of ['', '.', '..', '../a.php', 'a/../b.php', './a.php', '/a.php', 'a//b.php', 'a/']) {
    assert.equal(isSafeDataPath(value), false, JSON.stringify(value));
  }
});

test('拒绝 Windows 路径、反斜杠及编码的目录穿越', () => {
  for (const value of ['C:/a.php', 'a\\b.php', '..\\a.php', '%2e%2e/a.php', 'a/%2f/b.php']) {
    assert.equal(isSafeDataPath(value), false, JSON.stringify(value));
  }
});

test('拒绝控制字符及路径段首尾空格', () => {
  for (const value of ['a\0.php', 'a\n.php', 'a\t.php', ' a/b.php', 'a /b.php', 'a/ b.php', 'a/b.php ']) {
    assert.equal(isSafeDataPath(value), false, JSON.stringify(value));
  }
});
