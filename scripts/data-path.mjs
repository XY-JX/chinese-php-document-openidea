// 独立的纯函数，测试时不下载数据或执行第三方依赖。
export function isSafeDataPath(relative) {
  return relative.split('/').every(part => /^[a-zA-Z0-9_. -]+$/.test(part)
    && part.trim() === part && part !== '.' && part !== '..');
}
