# 自动生成的中文文档表

此目录不附带未经确认许可的历史数据。用户在云端确认 NOTICE.md 中的许可检查点后，构建过程生成：

- functions.json：可读的函数索引及每项来源路径。
- functions.rs：Rust 有序静态表，由插件编译时嵌入；不在 Hover 时解析 JSON。
- coverage.json：输入文件数、原始声明数、归并后的函数数、长度限制简化数，以及 `normalizedFiles` 历史修补记录和 `duplicateFunctions` 已登记重复组的来源、变体数量。

固定历史数据中的 8 组已知重复允许按明确来源及次数归并，保留不同签名与文档；完全相同的正文只展示一次。函数索引对这些条目额外保留 `sources` 和 `variants`。其他重复和来源异常继续中止构建，不静默覆盖。

必须先运行数据构建再运行 cargo test 或 cargo build。最终安装包不需要单独安装数据文件，也不联网查询文档。
