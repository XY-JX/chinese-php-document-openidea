# 插件市场发布（l0ng-ai/openidea-plugins 登记）

本目录是登记仓库 PR 的**待提交内容**，供对照核验，不随插件包分发。

## 身份与密钥

| | |
|---|---|
| 发布者 id | `xy-jx`（插件 id 前缀：`xy-jx.*`） |
| 公钥 | `eS7EuHBhAIMkKO3RanAf2hTmrCMQUo91ZuH4Ah8IKvg=` |
| 私钥 | 项目根目录 `xy-jx.key`（已被 `.gitignore` 的 `*.key` 排除，**绝不提交**） |

私钥保管：异地备份一份；泄露或丢失时在登记仓库开 issue 申请吊销/换钥（换钥用 `openidea-plugin endorse` 生成背书）。

## 发布流程（每发一版重复 2–4）

1. **CI 签名密钥（一次性）**：GitHub 仓库 Settings → Secrets and variables → Actions → New secret，
   名称 `PLUGIN_SIGNING_KEY`，值为 `xy-jx.key` 文件的完整文本内容。工作流打包时自动签名。
2. **打 tag**：版本三/四源同步（含 `Cargo.lock`）并推送 main 后执行
   `git tag -a v0.4.0 -m "…" && git push origin v0.4.0`；CI 构建签名包并创建 GitHub Release。
3. **核对 sha256**：下载 Release 的 `SHA256SUMS`，把 `xy-jx.chinese-php-document-0.4.0.oiplugin`
   的哈希值替换进 [`plugins/xy-jx.chinese-php-document.toml`](plugins/xy-jx.chinese-php-document.toml)
   （本文件当前占位的是本地演练构建的值，**必须以 CI 产物为准**）。
4. **提交登记 PR** 到 [l0ng-ai/openidea-plugins](https://github.com/l0ng-ai/openidea-plugins)：
   - `publishers/xy-jx.toml` → 仓库 `publishers/` 目录（首次注册发布者，以后只改插件文件）
   - `plugins/xy-jx.chinese-php-document.toml` → 仓库 `plugins/` 目录
   - 发新版本 = 在 `plugins/…toml` 追加一段 `[[versions]]`；旧版本保留。

PR 描述可引用：插件为离线 PHP 中文文档悬浮（数据源自 `php/doc-zh`，CC BY 3.0+，署名见包内
NOTICE.md）；能力仅 `project.read`/`events`（低）与可选 `project.write`（高，仅开关写项目设置）；
源码公开、可按 CI 复现构建。

## 登记后

- 登记仓库 CI 校验 SHA-256、`openidea-plugin check` 与签名，发布其索引；OpenIDEA 约一小时内并入市场。
- 用户在 **设置 › 插件 › 插件市场** 搜「PHP 中文文档」安装；更新走每日检查自动提示。
