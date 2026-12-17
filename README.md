# FlClash-Smart

[![Sync & Build](https://github.com/iCyrene093/FlClash-Smart/actions/workflows/sync-and-build.yml/badge.svg)](https://github.com/iCyrene093/FlClash-Smart/actions/workflows/sync-and-build.yml)
[![Latest Release](https://img.shields.io/github/v/release/iCyrene093/FlClash-Smart?label=Release&color=blue)](https://github.com/iCyrene093/FlClash-Smart/releases/latest)

> 🚀 **全自动构建与发布**：持续跟踪 [concord-net/FlClash](https://github.com/concord-net/FlClash) 官方发布与 [vernesong/mihomo](https://github.com/vernesong/mihomo) Smart 内核更新。每 24 小时自动检测，全自动编译并发布集成 **Smart 智能策略组**的 **Windows** 与 **Android** 客户端安装包。

---

## 💡 特性与改进

1. **原生集成 Smart 内核**：
   * 原生支持 `type: smart` 策略组与预训练 **LightGBM 机器学习模型**，综合考量节点延迟、历史丢包率与成功率自动动态选优。
2. **包含官方级安装包（开箱即用，无需手动替换）**：
   * **Windows**：提供 `Setup.exe` 安装包（自动创建快捷方式与卸载程序）和绿色便携版 `.zip`。
   * **Android**：提供主流 `arm64-v8a`、`armeabi-v7a`、`x86_64` 的完整 Release APK 安装包，下载直接安装启动。
3. **原生重定向应用内更新**：
   * 客户端源码层已将更新检测地址重定向至本仓库 `iCyrene093/FlClash-Smart`。
   * 当本仓库有新构建发布时，客户端内点击“检查更新”或自动更新会直接提示并从本仓库下载最新 Smart 版本，不再跳回原项目。
4. **解绑强制修改 & UI 全面适配“不修改”**：
   * 借鉴 **Nikki** 的非侵入设计哲学，客户端主要负责流量控制与必要生命周期，**不再无脑覆盖或破坏内核配置**。
   * **端口与覆写**：端口配置为 `0` 时在 UI 中统一显示为 **“不修改”**，保留订阅原有端口设定。
   * **局域网代理三态支持**：设置与仪表盘均支持选择 **“开启 / 关闭 / 不修改”**，保持与配置一致体验。
   * **外部控制器与秘钥解绑**：外部控制器开关关闭时显示 **“不修改 (跟随配置)”**，保留隐藏的秘钥编辑入口，允许在不强制接管控制器开关的前提下自由配置秘钥，且关闭时绝不再清空已有秘钥。
5. **优化默认行为**：
   * 默认**关闭系统代理**（防止启动时意外全局接管）。
   * 默认**开启仅统计代理流量**。
   * 默认**开启日志捕获**。
   * 默认**开启资源自动更新开关**。
6. **资源加速镜像与 Smart MODEL 专区**：
   * Geo 资源下载默认前缀拼接高速加速代理（`https://v6.gh-proxy.org/`）。
   * 资源管理页面加入 **“覆写资源链接”** 开关（默认关闭，不侵入订阅自带的资源下载源）。
   * 新增 **Smart 专区分栏**：配置与维护 `MODEL`（`lgbm-url`，LightGBM 模型文件 `Model.bin`），在“更新全部”时同步拉取更新。
7. **仪表盘体验升级**：
   * 内网 IP 卡片实时准确显示局域网代理的**当前实际运行状态**（开启/关闭），点击卡片可随时在“开启 / 关闭 / 不修改”间自由切换。
   * 内网 IP 卡片右上角集成**Web 控制面板快捷按钮**，点击即可在默认浏览器中一键打开 `127.0.0.1:<端口>/ui`（自动携带控制器秘钥）。
8. **特殊适配 vernesong 覆盖式内核发布**：
   * 针对 vernesong 的 `Prerelease-Alpha` 覆盖式发布机制，通过动态抓取 Commit SHA 进行比对，客户端发布兼容稳定版或内核发布提交变化时自动触发构建。

---

## 📥 下载与安装

旧版客户端仍可能指向原仓库或无法解析带内核哈希的标签，请先手动安装一次新版。

前往 👉 [**Releases 页面**](https://github.com/iCyrene093/FlClash-Smart/releases) 下载最新版本。

| 操作系统 | 适用设备 | 文件名 | 说明 |
| :--- | :--- | :--- | :--- |
| **Windows** | 64 位电脑 (x64) | `FlClash-*-windows-amd64-setup.exe` | **推荐**，安装向导程序，双击直接安装 |
| **Windows** | 64 位电脑 (x64) | `FlClash-*-windows-amd64-portable.zip` | 绿色便携版，解压即用 |
| **Android** | 绝大多数安卓手机 | `FlClash-*-android-arm64.apk` | **推荐**，64位手机安装包，直接安装 |
| **Android** | 老旧设备/电视盒子 | `FlClash-*-android-armv7.apk` | 32位架构设备安装包 |
| **Android** | 电脑模拟器 / 平板 | `FlClash-*-android-amd64.apk` | x86_64 架构安装包 |
| **Windows (独立内核)** | 已有客户端用户 | `FlClashCore-windows-amd64.exe` | 独立 Smart 内核，重命名为 `FlClashCore.exe` 替换现有安装目录 |

---

## ⚙️ 自动化构建机制

* **定时检测**：默认分支上的 GitHub Actions 每天 UTC 00:00（北京时间 08:00）检查一次。Fork 后需在 Actions 页面启用工作流。GitHub 可能延迟调度。
* **上游选择**：按发布时间查找仍提供 Go 内核目录的最新 FlClash 稳定版，使用该版本指定的 Clash.Meta 子模块。上游 v0.9.6 已改用 Concord，无法直接集成 mihomo，工作流会显示警告并回退至兼容版本（当前为 v0.9.5）。
* **按需构建**：比较上游客户端标签与 `vernesong/mihomo` 的 `Prerelease-Alpha` 标签所指的完整提交号。任一变化都会构建两个平台。两端使用同一内核提交，来源记录在 Release 说明中。
* **升级版本**：首次构建沿用上游版本，如 `0.9.5`。仅 Smart 内核更新时，依次发布 `0.9.5.1`、`0.9.5.2`。上游客户端升级后重新从三段版本号开始。GitHub 标签加 `v` 前缀，例如 `v0.9.5.1`。安装包和校验文件采用相同版本号，例如 `FlClash-0.9.5.1-SHA256SUMS`。Android 内部版本代码随工作流运行编号递增。
* **手动构建**：支持在 Actions 中选择平台及强制重建。同一上游组合重建时复用版本号。新版本只构建一个平台时保留为草稿，另一平台补齐后再发布。定时任务会重试未完成的构建。

---

## 💖 致谢

* [concord-net/FlClash](https://github.com/concord-net/FlClash) - 优秀的跨平台客户端
* [vernesong/mihomo](https://github.com/vernesong/mihomo) - 强大的 Smart 智能策略组内核
* [MetaCubeX/mihomo](https://github.com/MetaCubeX/mihomo) - 核心基础协议库
