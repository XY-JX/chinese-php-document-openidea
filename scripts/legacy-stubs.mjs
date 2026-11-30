// 历史数据的定点规范化；原始下载文件不改写。
export function normalizeLegacyStub(source, sourcePath) {
  if (sourcePath !== 'Reflection/Reflection.php') return source;

  // 固定 b1fc4033 数据中，getFunctions() 的 PHPDoc 被插入 defined() 文档。
  // 只消除这次插入多出的开闭定界符，不修改声明、不跳过文件。
  const opening = /(\r?\n[ \t]*\* Gets extension functions\r?\n[ \t]*\* @link http:\/\/php\.net\/manual\/en\/reflectionextension\.getfunctions\.php\r?\n)(\/\*\*)(?=\r?\n\*<div id="function\.defined")/g;
  const closing = /^([ \t]*\* @return ReflectionFunction\[\] An associative array of <b>ReflectionFunction<\/b> objects,)\*\/(?=\r?$)/gm;
  const starts = [...source.matchAll(opening)];
  const ends = [...source.matchAll(closing)];
  if (starts.length === 0 && ends.length === 0) return source;
  if (starts.length !== 1 || ends.length !== 1 || starts[0].index >= ends[0].index) {
    throw new Error(`历史存根修补边界不匹配：${sourcePath}`);
  }
  const begin = starts[0].index + starts[0][1].length;
  const end = ends[0].index + ends[0][1].length;
  return source.slice(0, begin) + '   ' + source.slice(begin + 3, end) + '  ' + source.slice(end + 2);
}
