# CC Switch 定制版（feat/codex-turn-compactor）

基于 [farion1231/cc-switch](https://github.com/farion1231/cc-switch) v4.0.66 的个人 fork，在本地代理（127.0.0.1:15721）里内置了 Codex 对话自动压缩。原版功能、文档与下载见上游仓库。

[简体中文](README_ZH.md) | [繁體中文](README_ZH-TW.md) | [日本語](README_JA.md) | [한국어](README_KO.md) | [Deutsch](README_DE.md) | [Русский](README_RU.md) | [Türkçe](README_TR.md) | [Português-BR](README_BR.md)

## 这个分支改了什么

- **Codex 百轮自动压缩**：Codex 走 CC Switch 本地路由时，每 N 轮请求把较早的对话折叠成摘要（默认 85 轮触发、保留最近 25 轮），同时支持「轻量新会话交接」模式和 `previous_response_id` 快照还原；配置读写 `~/.xingchi-compactor/config.json`，保存即生效，无需重启。
- **内联图片自动压缩**：请求里超过约 950KB 的内联图片，经 macOS `sips` 阶梯压缩到阈值以内。
- **星驰会话标识轮换**：折叠改写历史前缀时同步轮换会话标识（请求头与 `client_metadata`），避开上游「历史回退 / 前缀滑窗篡改」的 400 拦截。
- **新的入口界面**：主窗口侧栏左下角第一栏（MCP 上方）独立的「自动压缩」页；菜单栏面板新增「压缩」标签页（在「用量」旁边）；两处都带三个统计数字，并可开启每 2 秒的实时刷新。
- **屏蔽应用内升级**：保留「检测到新版本」提示，但不再出现一键更新 / 自动下载 / 安装提示。

## 界面预览

主窗口侧栏第一栏的「自动压缩」页：

![compactor page](docs/images/fork/compactor-page.png)

菜单栏面板的「压缩」标签页：

<img src="docs/images/fork/tray-compactor-tab.png" alt="tray compactor tab" width="320">

## 构建

```bash
cd src
CARGO_PROFILE_RELEASE_STRIP=none CARGO_BUILD_JOBS=3 pnpm tauri build --bundles app
```

产物在 `src-tauri/target/release/bundle/macos/CC Switch.app`（updater 签名缺少私钥的报错可忽略）。

## 原版

CC Switch 原项目：[farion1231/cc-switch](https://github.com/farion1231/cc-switch)，原版 README 见上游仓库的 `README.md` / `README_ZH.md` 等文件。
