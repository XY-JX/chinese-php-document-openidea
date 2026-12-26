# 第三方来源、署名与数据许可

本适配项目与 JetBrains、OpenIDEA、PHP Documentation Group 及翻译小组无隶属或背书关系。插件自身代码采用 MIT；文档内容保留原作品的许可，不将混合内容整体重新许可为 MIT。

## 1. PHP 手册中文译本（php/doc-zh）

- 作品：PHP Manual，中文译本及其贡献者。
- 署名：PHP Documentation Group 与中文翻译小组；原文及原文版权声明见 https://www.php.net/manual/en/copyright.php 。
- 来源仓库：https://github.com/php/doc-zh （官方 DocBook 仓库，非镜像）。
- 数据提交：随发布构建解析上游默认分支最新提交并按提交号下载；本次构建使用的提交号记录在 Release 产物 `toolchain.txt`（`php/doc-zh: <sha>` 行）与构建日志。迁移期兜底快照（上游把 PECL 扩展文档迁出主仓库期间补缺页用）固定为 https://github.com/php/doc-zh/commit/68527e1ddb0ac62a31cde2bd10c0095a3c10bc3c ，归档 SHA-256 校验后整目录补入。
- 许可：Creative Commons Attribution 3.0 License or later。
- 许可全文 URI：https://creativecommons.org/licenses/by/3.0/legalcode 。
- 本项目的变更：从 `reference/**/functions/*.xml` 提取顶层函数页，展开构建期实体，解析 DocBook 结构，转换为 Markdown 悬浮排版（中文标题置顶、签名规范化、章节裁剪）；超长条目只保留官方手册入口。此为格式改编，不是官方翻译的新版本。
- 悬浮内容附对应官方中文手册入口，署名随包分发且不删除原有适用的版权、署名及免责声明。

### 译者署名

以下署名提取自各函数页注释中的 CREDITS 与 Maintainer 字段（构建时写入 `data/coverage.json`），代表本插件所收录页面的译者与维护者：

???、胡搞、金程晨、徐骁、叶江楠、邹松、Altair、anonymous #51013、avenger、Avenger、bear、class007、daijie、dallas、duanxiaoqiang、Gregory、Haohappy、haytoo、her-cat、HonestQiao、hytest、ichenshy、Jade Yuan、jakquan、Jeff Liu、Jerry、jhdxr、Jie Dai、lacatoire、Laruence、LI XiangChen、lm92、Luffy、micky、min shan、mowangjuanzi、nio、nyx、Panda、Singi、songmeifeng、sunshareall0709、Szopen Xiao、WeijianZhang、xuke、yincheng、yiping lu、YisonZhao、yqszxx、yuanyuqiang、zhoumengkang

完整清单以安装包内 `coverage.json` 的 `credits` 字段为准。

## 2. php/doc-en 实体回退（entities）

- 来源仓库：https://github.com/php/doc-en （PHP 手册英文源）。
- 数据提交：随发布构建解析上游默认分支最新提交；本次构建使用的提交号记录在 Release 产物 `toolchain.txt`（`php/doc-en entities: <sha>` 行）。迁移期兜底快照固定为 https://github.com/php/doc-en/commit/c3020fde9f8101f72fec121f96873d7eb3e0f6a2 ，归档 SHA-256 校验后整目录补入。
- 使用范围：`entities/*.ent` 与 `language-snippets.ent` 中的实体定义，仅作**未定义实体的回退**（类型词、URL、中性片段）；中文译本已定义的实体一律以中文为准。
- 许可：与 PHP Manual 相同，CC BY 3.0+；署名同上（PHP Documentation Group）。
- 另有 3 个引用来自 doc-base 构建期机制、固定数据中无定义，已登记处置并记入 `coverage.json` 的 `missingEntities`：`errors.no.unusual.errors`、`errors.no.unusual.warnings`（仅出现在跳过的错误章节，展开为空）、`reference.strings.charsets`（文件包含实体，按 `reference/strings/charsets.xml` 内容展开）。

## 3. OpenIDEA Rust SDK

- 来源：https://github.com/l0ng-ai/openidea 。
- 固定 SDK 提交：`7e204e15aed6c2305d36e565c8133a2b03639484`，应用版本 v0.1.63，插件 API 1.26（0.6.0 起；0.5.x 及更早为 `ba880dac…` / v0.1.55 / API 1.18）。
- Copyright OpenIDEA contributors；Apache-2.0，许可全文随云端安装包附在本文件末尾。
- 本项目通过 SDK 注册编辑器 provider 与后台文档索引器（悬浮/补全/签名帮助/行内提示/诊断/文档索引），不修改 SDK 源码。

## 4. 构建依赖

- @xmldom/xmldom（MIT）：仅用于源码构建期解析 DocBook，不打包进插件。
- 依赖固定在 package-lock.json，源码使用者应遵守其许可。

## 覆盖范围与限制

- 仅收录官方译本中含中文内容的顶层函数页；不收录类方法；跳过更新日志、错误章节等非悬浮必需内容。
- 签名按译本当前内容规范化渲染（含联合类型与默认值），与你所用 PHP 版本的行为可能不同，以官方手册对应页为准。
- 数据随发布自动跟随上游最新提交（`scripts/fetch-manual.mjs` 解析默认分支 HEAD，提交号记入 `toolchain.txt` 溯源）；迁移期以固定快照整目录补上游已迁出的扩展文档（哈希校验）。译者署名每次构建随 `data/coverage.json` 重新生成，改动数据管线后需重新核对本文件。
