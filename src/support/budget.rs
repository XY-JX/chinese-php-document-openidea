//! 调用预算守卫（API 1.26）：`host::call_budget()` 给出本次调用剩余毫秒数。
//! 重活与多步远程链在每步前查余量，不足即止——晚到的结果会被宿主丢弃，
//! 提前拿部分结果比整批丢弃好。

use openidea_plugin::host;

/// 剩余毫秒数：answer_ms 与 interrupt_ms 取小；调用方等待完成时按 interrupt_ms。
pub(crate) fn remaining_ms() -> u32 {
    let budget = host::call_budget();
    budget.answer_ms.unwrap_or(budget.interrupt_ms).min(budget.interrupt_ms)
}

/// 是否还剩至少 `min_ms` 毫秒。预算未知（0）时保守返回 false，由调用方走缓存。
pub(crate) fn budget_ok(min_ms: u32) -> bool {
    remaining_ms() >= min_ms
}

/// 预算守卫常量——三档时间片（0.6.0，对齐 laravel-openidea 的时间片扫描实践）：
/// 编辑路径单步（悬停/补全/定义/行内）最低余量，provider 总预算 50ms。
pub(crate) const PROVIDER_SLICE_MS: u32 = 8;
/// 事件上下文（文件打开/保存/变更）单步扫描最低余量。
pub(crate) const EVENT_SLICE_MS: u32 = 15;
/// 预热/重建类批量扫描单步最低余量（不足则下轮再续）。
pub(crate) const WARM_SLICE_MS: u32 = 30;

/// 旧名兼容：编辑路径单步守卫。
pub(crate) const STEP_MIN_MS: u32 = PROVIDER_SLICE_MS;
/// 旧名兼容：大扫描守卫。
pub(crate) const SCAN_MIN_MS: u32 = WARM_SLICE_MS;

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    #[test]
    fn mock_budget_defaults_generous() {
        let _mock = MockHost::install();
        // MockHost 默认预算充裕，守卫放行。
        assert!(budget_ok(STEP_MIN_MS));
    }

    #[test]
    fn zero_budget_blocks() {
        let mock = MockHost::install();
        mock.set_call_budget(Some(0), 0);
        assert!(!budget_ok(STEP_MIN_MS));
        assert_eq!(remaining_ms(), 0);
    }

    #[test]
    fn answer_ms_caps_remaining() {
        let mock = MockHost::install();
        mock.set_call_budget(Some(5), 400);
        assert_eq!(remaining_ms(), 5);
        assert!(!budget_ok(STEP_MIN_MS));
        assert!(budget_ok(4));
    }
}
