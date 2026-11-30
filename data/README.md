# 自动生成的中文文档表

此目录不附带未经确认许可的历史数据。用户在云端确认 NOTICE.md 中的许可检查点后，构建过程生成：

- functions.json：可读的函数索引及每项来源路径。
- functions.rs：Rust 有序静态表，由插件编译时嵌入；不在 Hover 时解析 JSON。
- coverage.json：输入文件、中文函数及因长度限制而简化的条目数量。

必须先运行数据构建再运行 cargo test 或 cargo build。最终安装包不需要单独安装数据文件，也不联网查询文档。
