//! PHP 中文文档 · OpenIDEA 插件入口。
//!
//! 分层：
//! - `app`：核心状态与生命周期
//! - `capability`：SDK 能力实现（悬浮 / 补全 / 跳转 / 诊断 / 签名帮助 / 行内提示）
//! - `content`：文档表与卡片内容生成
//! - `parse`：PHP 源码解析（扫描 / 调用 / 接收者 / docblock）
//! - `support`：项目注解索引、设置同步、位置工具

mod app;
mod capability;
mod content;
mod parse;
mod support;

use openidea_plugin::register_plugin;

use crate::app::ChinesePhpDocument;

register_plugin!(ChinesePhpDocument, providers, hover, diagnostics, language_features, inlay_hints);
