//! 数据条目连续性护栏：与上一次确认过的条目基线比对。
//!
//! 上游正做扩展文档迁移（migrated-extensions），布局重组可能让条目静默缩水；
//! 骤降超过容忍度即报错，提示检查迁移期兜底或有意重组后更新基线。

/// 与基线比对条目数：返回问题描述列表（空 = 通过）。
/// `tolerance` 为允许的最大降幅（0.15 = 15%）；增长与小幅波动均放行。
export function checkBaseline(current, baseline, tolerance = 0.15) {
  const problems = [];
  for (const [key, label] of [
    ['builtinNames', '函数条目'],
    ['functions', '中文译文'],
    ['constantsTotal', '常量条目'],
  ]) {
    const now = current[key] ?? 0;
    const was = baseline[key] ?? 0;
    if (was > 0 && now < was * (1 - tolerance)) {
      problems.push(`${label} ${was} → ${now}（降幅 ${(100 * (1 - now / was)).toFixed(1)}%）`);
    }
  }
  return problems;
}
