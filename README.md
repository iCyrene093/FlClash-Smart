# FlClash-Smart

[![Sync & Build](https://github.com/iCyrene093/FlClash-Smart/actions/workflows/sync-and-build.yml/badge.svg)](https://github.com/iCyrene093/FlClash-Smart/actions/workflows/sync-and-build.yml)
[![Latest Release](https://img.shields.io/github/v/release/iCyrene093/FlClash-Smart?label=Release&color=blue)](https://github.com/iCyrene093/FlClash-Smart/releases/latest)

从 **v0.9.6** 起，FlClash-Smart 在 [FlClash](https://github.com/concord-net/FlClash) 使用的 [Concord](https://github.com/concord-net/concord) 内核中完成了 **Smart 策略组的完整功能适配**。原有的延迟探测、站点记忆、节点优先级、故障剔除和重试机制，现可配合 LightGBM 选路、ASN 分组、训练样本采集和模型更新一起使用。

[下载最新版本](https://github.com/iCyrene093/FlClash-Smart/releases/latest) · [查看发布记录](https://github.com/iCyrene093/FlClash-Smart/releases) · [查看构建状态](https://github.com/iCyrene093/FlClash-Smart/actions/workflows/sync-and-build.yml)

## 下载与升级

各平台均内置适配后的 Concord 内核、`Model.bin` 和 ASN 数据库。应用内检查更新指向本仓库，版本号与上游稳定版一致。仅 Smart 更新时追加第四段数字，例如 `0.9.6.1`。

| 平台 | 架构 | 安装包 |
| --- | --- | --- |
| Android | arm64、armv7、amd64 | APK，多数手机选 arm64 |
| Windows | amd64、arm64 | `setup.exe` 安装版或 `portable.zip` 便携版 |
| macOS | amd64（Intel）、arm64（Apple Silicon） | DMG |
| Linux | amd64、arm64 | DEB、RPM 或 AppImage |

Windows 用户请安装完整客户端或解压整个便携包。Helper 和 Concord 会校验配套的内核及动态库，单独替换可执行文件会导致校验失败。

## 启用 Smart

已有 `type: smart` 策略组的用户可直接在组内添加 `uselightgbm: true`。下例同时开启 ASN 选路和模型自动更新。请把节点名换成配置中的实际名称，并在规则中引用该组。

```yaml
lgbm-url: https://github.com/vernesong/mihomo/releases/download/LightGBM-Model/Model.bin
lgbm-auto-update: true
lgbm-update-interval: 72  # 小时
profile:
  smart-collector-size: 100  # MiB
proxy-groups:
  - name: Smart
    type: smart
    proxies: [节点A, 节点B]  # 替换为实际节点名
    url: https://www.gstatic.com/generate_204
    interval: 300
    uselightgbm: true
    prefer-asn: true
    collectdata: false
    sample-rate: 0.1
```

### 选路和模型

| 配置项 | 作用 |
| --- | --- |
| `uselightgbm` | 启用模型推理。内核按组、目标、节点和 TCP/UDP 分开统计，累计两次连接结果后用预测权重调整节点分数。 |
| `prefer-asn` | 按目标 ASN 汇总评分。共享网络或缺少 ASN 数据时按站点区分。 |
| `policy-priority` | 按节点名设置优先级系数，例如 `'香港:1.5;日本:1.2'`。系数越大，节点越优先。 |
| `lgbm-url` | 模型下载地址。默认使用配置中的链接，开启客户端的“覆写资源链接”后采用资源页设置。 |
| `lgbm-auto-update`、`lgbm-update-interval` | 控制自动更新和更新间隔。自动更新默认关闭，间隔默认 72 小时。 |

资源页的 **Smart → MODEL** 支持手动更新，“更新全部”也包含模型。内核每 30 秒检查本地模型变更，通过校验后热加载。模型不可用时继续使用基础选路逻辑，更新失败时保留内存中的有效模型。

内核为模型准备 32 项特征，连接历史保存在内存中。丢包相关特征由连接失败情况估算，不能等同于 TCP 重传率。

### 训练样本

`collectdata` 默认关闭。开启后，内核按 `sample-rate` 指定的比例将样本写入工作目录下的 `smart_weight_data.csv`。取值范围为 `0 < sample-rate ≤ 1`，默认 1。文件达到 `profile.smart-collector-size` 指定的上限后停止追加，默认 100 MiB。

**样本包含域名、IP、节点名等敏感信息。** 使用预训练模型无需开启采集。请妥善保管 CSV 文件。

## 自动构建与发布

1. 默认分支的 GitHub Actions 每天 UTC 00:00（北京时间 08:00）检查一次 FlClash 稳定版和 [vernesong/mihomo 的 Prerelease-Alpha](https://github.com/vernesong/mihomo/releases/tag/Prerelease-Alpha) 所指的提交。任一变化都会触发构建。
2. 构建使用客户端锁定的 Concord 子模块，应用 [集成补丁](concord/integration.patch) 和 [Smart 的 Rust 实现](concord/smart)。构建时从固定的 Smart 提交提取 ASN、域名、端口和地区分类表。Go 侧新增算法需要单独移植。
3. 发布前核对 15 个安装包的名称、大小和 SHA-256，生成 `manifest.json` 和 `FlClash-<版本>-SHA256SUMS`。新版本产物未齐时保留为草稿。
4. 手动运行工作流可选择平台或强制重建。补建时选择 `all`，在 `resume_run` 中填入运行 ID（多个 ID 用逗号分隔），即可复用同一分支、同一版本和相同源码的有效产物。

感谢 [FlClash](https://github.com/concord-net/FlClash)、[Concord](https://github.com/concord-net/concord)、[vernesong/mihomo](https://github.com/vernesong/mihomo) 和 [MetaCubeX/mihomo](https://github.com/MetaCubeX/mihomo)。

## Smart 上游变更提醒

每天北京时间 08:00，独立工作流会检查 vernesong/mihomo 的 `Prerelease-Alpha` 发布源码。Smart 推理、评分、统计、采集实现或其他文件中的 Smart 配置相关代码发生变化时，会创建 GitHub Issue 并 @仓库所有者，提示人工评估及适配 Concord。提醒附带比较范围、目标提交和文件列表，同一目标提交仅提醒一次，关闭 Issue 后也不会重复提醒。

首次比较以当前 Rust 适配所参考的 `1348c4d2dee81f6941443b3d8b8a78a602b3d89c` 为基准，后续从最近一次提醒的提交继续比较。分类表、注释或重构也可能触发提醒，需要人工判断是否影响算法。模型文件单独更新不在本提醒范围内。

默认通知 `@iCyrene093`。Fork 后默认通知 Fork 所有者，也可通过仓库 Actions 变量 `SMART_NOTIFY_USER` 指定接收提醒的 GitHub 用户。邮件或推送的送达方式取决于接收者的 GitHub 通知设置。
