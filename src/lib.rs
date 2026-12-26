//! PHP 中文文档 · OpenIDEA 插件入口。
//!
//! 分层：
//! - `app`：核心状态与生命周期
//! - `capability`：SDK 能力实现（悬浮 / 补全 / 跳转 / 诊断 / 签名帮助 / 行内提示）
//! - `content`：文档表与卡片内容生成
//! - `parse`：PHP 源码解析（扫描 / 调用 / 接收者 / docblock）
//! - `support`：注解导入辅助、设置同步、位置工具

// 字节切片/索引 panic 是本项目复发 3 次的事故源（0.5.8/0.5.10 两次热路径崩溃）。
// 默认全 crate 禁用无界索引/切片；手写扫描器的有界字节游标与历史模块以
// `#![allow]` 显式豁免并注明理由——新代码必须用 `get()`/`floor_char_boundary`。
#![deny(clippy::indexing_slicing)]

mod app;
mod capability;
mod content;
mod parse;
mod support;

use openidea_plugin::register_plugin;
// hover_actions 的导出宏在本 crate 侧直接调方法，需 trait 在场（仅 wasm 展开用到）。
#[cfg(target_arch = "wasm32")]
use openidea_plugin::language_features::HoverActions;

use crate::app::ChinesePhpDocument;

register_plugin!(ChinesePhpDocument, providers, hover, diagnostics, language_features, inlay_hints, indexing, search, hover_actions, hover_append);
