# 插件市场发布（l0ng-ai/openidea-plugins 登记）

本目录是登记仓库 PR 的**待提交内容**，供对照核验，不随插件包分发。

## 身份与密钥

| | |
|---|---|
| 发布者 id | `xy-jx`（插件 id 前缀：`xy-jx.*`） |
| 公钥 | `eS7EuHBhAIMkKO3RanAf2hTmrCMQUo91ZuH4Ah8IKvg=` |
| 私钥 | 项目根目录 `xy-jx.key`（已被 `.gitignore` 的 `*.key` 排除，**绝不提交**） |

私钥保管：异地备份一份；泄露或丢失时在登记仓库开 issue 申请吊销/换钥（换钥用 `openidea-plugin endorse` 生成背书）。

## 发布流程

登记操作的完整流程（自动提审、手动兜底、API 凭据、收录检查、PR 维护）见
[DEVELOPMENT.md](../DEVELOPMENT.md) §5.4。要点：发新版本 = 在 `plugins/xy-jx.chinese-php-document.toml`
追加一段 `[[versions]]`（version / package URL / sha256），旧版本保留；`publishers/xy-jx.toml`
首次注册发布者，以后只改插件文件。

PR 描述可引用：插件为离线 PHP 中文文档悬浮（数据源自 `php/doc-zh`，CC BY 3.0+，署名见包内
NOTICE.md）；能力为 `project.read`/`events`（低）、可选 `storage`（低，小状态）、可选
`code.semantics`（低，hover-append 延迟中文增强）与可选 `project.write`（高，仅开关写项目设置
与生成 `_ide_helper.php` 桩文件）；源码公开、可按 CI 复现构建。

## 登记后

登记仓库 CI 校验哈希/签名/`check` 并发布索引，约一小时并入市场；收录检查三层与
本地缓存刷新方法见 [DEVELOPMENT.md](../DEVELOPMENT.md) §5.4「收录检查」。
