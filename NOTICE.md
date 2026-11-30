# 第三方来源、署名与数据许可检查点

本适配项目与 JetBrains、OpenIDEA、PHP Documentation Group 及上游插件作者无隶属或背书关系。新增适配代码采用 MIT；中文文档和历史存根保留各自的许可，不将混合数据集整体重新许可为 MIT。

## 1. PHP Manual 中文文档

- 作品：PHP Manual，中文译本及其贡献者。
- 署名：PHP Documentation Group；原文及原文版权声明见 https://www.php.net/manual/en/copyright.php 。
- 中文来源：https://www.php.net/manual/zh/ 。各函数的 Hover 另附对应官方手册入口。
- 许可：Creative Commons Attribution 3.0 License or later。
- 许可全文 URI：https://creativecommons.org/licenses/by/3.0/legalcode 。
- 本项目的变更：通过下述 php-doc 历史存根提取顶层函数的中文注释，去除主题颜色、脚本、图片及非官方链接，将 HTML 转换为 Markdown；超出悬浮大小限制的条目只保留官方手册入口。此为格式改编，不是官方翻译的新版本。
- 原作者及许可方不为本项目提供担保；不存在对本适配的认可或背书。本声明及原文 URI 必须随文档分发，不删除原有适用的版权、署名及免责声明。

## 2. phpstorm-stubs

- 来源：JetBrains/phpstorm-stubs 及其贡献者。
- 官方仓库：https://github.com/JetBrains/phpstorm-stubs 。
- 本项目所用历史副本：php-doc 提交 `b1fc4033c7d43a48a6ba6919cc4c8d8a93ab4438` 的 `doc_plugin/src/library/`。
- 该副本的 `README.md` 与 `composer.json` 声明 Apache-2.0；保留其适用的声明、署名及 Apache License 2.0 要求。
- 许可：https://www.apache.org/licenses/LICENSE-2.0 。云端打包时在本文件末尾附加 Apache-2.0 全文，该文本取自固定 OpenIDEA SDK 提交的 LICENSE。
- 本项目的变更：仅提取顶层函数签名与关联注释形成静态表，不执行存根，不提取或展示类方法。对固定副本 `Reflection/Reflection.php` 中 `getFunctions()` 方法注释被嵌套文档破坏的已知问题，仅在内存中消除多余的注释定界符，保持声明、字符位置与行号；不改写原始下载文件。修补过的文件记录于 `coverage.json` 的 `normalizedFiles`，遇到不匹配的损坏模式仍报错，不静默跳过。
- 本项目另外对固定副本中已逐组核对的 8 组重复函数来源进行归并：不同签名和正文按历史变体保留，完全一致的正文只展示一次，不将它们当作可同时执行的 PHP 定义。每组来源及原始变体数记录于 `coverage.json` 的 `duplicateFunctions`；未登记的重复、来源变化或次数异常继续报错，不以覆盖第一条或静默丢弃来通过构建。
- 已核实当前 php-doc 完整树没有 NOTICE 文件；尚未确定被复制的历史 phpstorm-stubs 精确提交，不能声称已经找齐该历史来源的一切附加声明。

## 3. Chinese PHP Document / php-doc

- 已知作者来源：fu wei / fw6669998；不推断或编造原作者版权年份。
- 源码：https://github.com/fw6669998/php-doc 。
- 固定数据提交：https://github.com/fw6669998/php-doc/commit/b1fc4033c7d43a48a6ba6919cc4c8d8a93ab4438 。
- JetBrains Marketplace 插件：12734，`Chinese PHP Document`，插件 ID `pers.fw.doc`。
- Marketplace API：https://plugins.jetbrains.com/api/plugins/12734 。核查时其中 `urls.licenseUrl` 指向 https://opensource.org/licenses/MIT 。
- **许可边界**：Marketplace 声明是对应已发布插件的 MIT 许可证据，但该源码仓库没有 LICENSE，不能直接认定该固定提交内所有自有贡献均附有明确 MIT 授权。对仓库数据的复用范围，发布者仍应向上游补证或取得许可；Marketplace 声明不能覆盖第三方内容的许可要求。
- 工作流仅接受手动运行或版本 tag push，不因普通分支 push 自动构建。手动运行要求执行者阅读本文件并勾选 `license_reviewed`；tag 构建和公开 Release 要求维护者事先核对使用及分发许可，并设置仓库 Actions variable `LEGACY_DOCS_LICENSE_REVIEWED=true`。未确认时停止构建；设置变量或勾选表单不创造任何上游未授予的权利。有疑问时不要构建或分发，应先向上游取得确认。
- 原上游若适用 MIT，其授权与免责声明正文如下（不改变原上游版权归属）：

> Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## 4. OpenIDEA Rust SDK

- 来源：https://github.com/l0ng-ai/openidea 。
- 固定 SDK 提交：`ba880dac06a921162ae71c0f402c3655096bb1c2`，应用版本 v0.1.55，插件 API 1.18。
- Copyright OpenIDEA contributors；Apache-2.0，许可全文随云端安装包附在本文件末尾。
- 本项目只通过 SDK 注册 HoverProvider，不修改 SDK 源码，不包含来自 JetBrains IntelliJ Platform 的图标。

## 5. 构建依赖

php-parser（BSD-3-Clause）、Turndown 及其依赖仅用于源码构建；不会将 node_modules 打包进插件。其原始许可由 npm 安装包保留。依赖固定在 package-lock.json，源码使用者也应遵守其许可。

## 历史数据限制

上游数据最后提交于 2022 年，主要为 PHP 4/5/7 时代文档。中文覆盖并不完整，签名和行为可能已过时。不能将这些内容作为 PHP 8+ 的完整或权威依据；请以链接中的当前官方 PHP 手册为准。
