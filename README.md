# FlClash-Smart

[![Sync & Build](https://github.com/iCyrene093/FlClash-Smart/actions/workflows/sync-and-build.yml/badge.svg)](https://github.com/iCyrene093/FlClash-Smart/actions/workflows/sync-and-build.yml)
[![Latest Release](https://img.shields.io/github/v/release/iCyrene093/FlClash-Smart?label=Release&color=blue)](https://github.com/iCyrene093/FlClash-Smart/releases/latest)

## 快速开始

**启用 Smart 只需改一行。** 在 `proxy-groups` 下找到正在使用的自动测速组，把 `type: url-test` 改成 `type: smart`。保留原组名、节点列表（`proxies`）或订阅来源（`use`），分流规则也不用改。

要同时使用**内置 LightGBM 模型**，在 `type` 下方以相同缩进加一行 `uselightgbm: true`。下面只展示改动的部分。

```yaml
type: smart
uselightgbm: true
```

保存并重新加载配置即可。已有 `type: smart` 的组只需把 `uselightgbm` 设为 `true`。不启用模型时，Smart 使用传统评分。两种方式都无需开启训练数据采集。

## 项目简介

FlClash-Smart 在 [FlClash](https://github.com/concord-net/FlClash) 的 [Concord](https://github.com/concord-net/concord) 内核中用 Rust 实现了 **Smart 策略组**。从 **v0.9.6.1** 起，传统评分和 LightGBM 预测会根据连接质量更新节点权重。重启后可继续使用本地学习历史，TCP 和 UDP 独立选路。

[下载最新版本](https://github.com/iCyrene093/FlClash-Smart/releases/latest) · [查看发布记录](https://github.com/iCyrene093/FlClash-Smart/releases) · [查看构建状态](https://github.com/iCyrene093/FlClash-Smart/actions/workflows/sync-and-build.yml)

## 本仓库移植了哪些 Smart 算法

**主要变化是让真实连接的表现影响下一次选路。** 例如，两个节点测速接近，但其中一个访问某站点时首字节慢、经常失败。现在 Smart 可按目标学习这段历史，下一次重排候选时把它纳入评分。即使关闭 LightGBM，也会使用移植的传统评分。自动选择时，历史高分不能让不健康的节点优先。当所有节点都未通过探测时，内核按兜底顺序尝试连接。

算法参考 [iCyrene093/mihomo Smart 的 Go 实现](https://github.com/iCyrene093/mihomo/tree/8bd579896f77c7f4515eb0c2524ad0029c08a82c/component/smart) 和 [策略组的选路代码](https://github.com/iCyrene093/mihomo/blob/8bd579896f77c7f4515eb0c2524ad0029c08a82c/adapter/outboundgroup/smart.go)。本仓库将计算逻辑[移植为 Rust](concord/smart)，通过 [Concord 集成补丁](concord/integration.patch) 接入实际 TCP 拨号、UDP 会话和连接统计。客户端继续使用 FlClash 锁定的 Concord 内核。

### 与上游 Concord 的差别

对照版本为 FlClash v0.9.7 锁定的 [Concord `75f4014f`](https://github.com/concord-net/concord/blob/75f4014f32e149732979cf167485820199263400/docs/compatibility.md)。该版本已支持 Smart 基础选路，[配置解析器](https://github.com/concord-net/concord/blob/75f4014f32e149732979cf167485820199263400/crates/config/src/group.rs) 会忽略模型、采集和 ASN 开关。

| 能力 | 上游 Concord 原生 Smart | 本仓库适配版 |
| --- | --- | --- |
| 节点排序 | 结合探测延迟、优先级和真实连接失败，按时间衰减 | 加入网页、交互、流媒体和传输四类传统评分。可启用 LightGBM，根据模型输出和优先级更新权重，再用指数移动平均平滑波动 |
| 实际连接质量 | 记录拨号、转发故障并临时剔除异常节点 | 区分建连与首个下载事件，统计上下行流量、峰值速率、持续时间和可归属的重传，分别用于评分和故障判断 |
| 目标与历史 | 按站点记忆节点并评估建连延迟 | 支持按规则、站点或 ASN 学习，共享网络可回退到站点。TCP、UDP 分开记忆和排序，重启后可恢复历史权重 |
| 故障恢复 | 节点级故障后尝试其他成员，支持手动选路 | TCP 先顺序尝试，再分批并发拨号。一轮尝试超过两个节点仍未成功时，后续每轮最多尝试两个节点。UDP 仅在建关联阶段重试。区分节点异常、站点拒绝和无响应，减少把局部问题扩大到整个规则的机会 |
| 模型与采集 | 不加载 LightGBM，也不生成训练样本 | 支持模型校验、热加载、损坏回退与可选的本地 CSV 采样。使用预训练模型不需要开启采集 |

**与 mihomo Smart 的对齐范围**　已移植特征编码、缩放、树推理、传统评分、权重更新、候选排序和故障反馈。Concord 继续使用自身的 DNS、协议栈、健康检查、任务调度及快照格式。并发获胜顺序、共享套接字统计和持久化细节可能不同。以上优势指相对该版 Concord 新增的选路依据和恢复能力，实际延迟和吞吐取决于节点与网络条件。

### FlClash v0.9.7 适配说明

从 [FlClash v0.9.7](https://github.com/concord-net/FlClash/releases/tag/v0.9.7) 到 v0.9.7.2，主要有以下变化。

#### Smart 如何选择节点？

- **测速正常，网页却打不开**　以前可能反复选中同一节点。现在某个网站迟迟不回复或多次加载中断时，Smart 会先为该网站换节点。
- **网站拒绝检测**　以前一次拒绝就可能导致出口 IP 改变。现在会用其他节点做对比，若都被拒绝就暂停检测。
- **短暂断网或切网**　以前正常节点可能被误判为故障。现在会对比其他节点能否连通，切网后也会忽略旧连接的结果，避免换回旧节点。
- **取消请求或唤醒设备**　以前应用取消请求或闲置连接断开也可能让节点被扣分。现在会先检查哪一方断开、之前是否收到回复，减少误判。
- **网页一直加载**　以前新请求可能反复使用失效的连接。现在旧连接持续无回应时，新请求和域名查询会改用其他连接。
- **游戏和语音**　以前连接不同服务器时可能频繁更换出口 IP。现在尽量沿用有回复的节点，失效后再换。

自动切换只影响新连接，**手动指定的节点不会自动更换**。升级时会清理旧版可能误记的故障，部分节点需要重新积累使用记录。

#### 代理设置有哪些变化？

- **启动代理**　以前端口还没就绪，更新订阅可能直接失败。现在会等端口就绪，最多 5 秒。系统代理优先使用可用的混合端口，其次用 HTTP 端口。
- **桌面端**　虚拟网卡（TUN）启动失败时，首页会提示未生效。若系统代理也没开，可点提示开启。Windows 复制的代理命令已改用 PowerShell 支持的格式。
- **Android**　以前关闭 IPv6 后，VPN 仍可能接管这类连接，导致应用刚连上就断开。现在会按设置跳过这些连接。更改代理端口后，请按提示重启 VPN。
- **配置和资源**　编辑器补齐了 Smart 选项，资源页恢复了“覆写资源链接”开关。模型更新会排队，避免同时改写同一文件。

**混合端口填 `0` 的区别**　客户端留空或填 `0` 表示跟随本地配置或已信任的订阅。配置文件中写 `mixed-port: 0` 会关闭混合端口，仍可用 `port` 单独设置 HTTP 端口。

## 下载与升级

各平台均内置适配后的 Concord 内核、`Model.bin` 和 ASN 数据库。GEO 数据库默认通过 `v6.gh-proxy.org` 镜像更新，镜像下载失败时改用对应的 GitHub 原地址。自定义地址不受影响。应用内检查更新指向本仓库，版本号与上游稳定版一致。仅 Smart 更新时追加第四段数字，例如 `0.9.6.1`。

| 平台 | 架构 | 安装包 |
| --- | --- | --- |
| Android | arm64、armv7、amd64 | APK，多数手机选 arm64 |
| Windows | amd64、arm64 | `setup.exe` 安装版或 `portable.zip` 便携版 |
| macOS | amd64（Intel）、arm64（Apple Silicon） | DMG |
| Linux | amd64、arm64 | DEB、RPM 或 AppImage |

Windows 用户请安装完整客户端或解压整个便携包。Helper 和 Concord 会校验配套的内核及动态库，单独替换可执行文件会导致校验失败。

## Smart 配置与隐私

<details>
<summary>可选配置示例（ASN 选路和模型自动更新）</summary>

如需按 ASN 选路和自动更新模型，可参考下面的配置。请把节点名换成实际名称，并在分流规则中引用 `Smart` 组。如果配置里已有 `profile` 或 `proxy-groups`，请将对应内容合并到已有配置中。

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

</details>

### 选路和模型

| 配置项 | 作用 |
| --- | --- |
| `uselightgbm` | 设为 `true` 启用模型。同一组内，一个节点对同一目标累计两次连接结果后，模型评分开始参与选路。关闭模型或模型不可用时使用传统评分。 |
| `prefer-asn` | 按目标所属网络（ASN）学习节点表现。遇到共享网络或缺少 ASN 数据时，按站点区分。 |
| `policy-priority` | 按节点名设置优先级系数，例如 `'香港:1.5;日本:1.2'`。系数越大，节点越优先。系数只影响排序，不会让连接正常的节点因评分过低被排除。 |
| `url`、`interval` | 设置节点健康检查地址和检查间隔。示例中每 300 秒检查一次。 |
| `lgbm-url` | 指定模型下载地址。开启客户端的“覆写资源链接”后，以资源页设置为准。 |
| `lgbm-auto-update`、`lgbm-update-interval` | 控制模型自动更新和更新间隔。默认关闭自动更新，默认间隔为 72 小时。 |

可在资源页的 **Smart → MODEL** 手动更新模型，“更新全部”也包含模型。更新失败时，内核会尝试继续使用最近一次有效的模型。

Smart 自动切换节点只影响新连接。手动指定节点后，即使连接失败也会保留该选择。需要自动切换时，请取消手动指定。

### Smart 的网络请求与本地数据

- **网络探测**　Smart 会通过代理节点查询出口信息，可能访问 Cloudflare Trace、ip.sb 和 ipwho.is。检查目标站点状态时，可能请求该站点的 `/robots.txt` 或 `/cdn-cgi/trace`，不会携带原始访问的凭据。为了对照结果，同一请求可能再经组内最多三个其他代理节点发出，不会选用直连节点或可能直连的子组作对照。启用 `prefer-asn` 后，内核可能额外发起 DNS 查询来辅助选路，每次最多等待 1 秒。超时后暂停这类额外查询约 30 秒，切换网络会提前恢复。
- **学习历史**　工作目录中的 `smart-<指纹>.json` 可能包含域名、IP、规则和节点名。历史记录在 7 天后过期。要清除历史，请先停止内核，再删除对应文件。
- **训练数据**　`collectdata` 默认关闭。开启后，内核将样本保存到工作目录下的 `smart_weight_data.csv`。文件可能包含域名、IP 和节点名，请妥善保管。关闭采集后，网络探测和本地学习仍会继续。
- **采集比例与容量**　`sample-rate` 的取值大于 0 且不超过 1，默认值为 1。示例中的 `0.1` 表示开启采集后约采样 10%。文件达到 `profile.smart-collector-size` 指定的上限后停止追加，默认上限为 100 MiB。

## 自动构建与发布

1. 默认分支的 GitHub Actions 每天 UTC 00:00（北京时间 08:00）检查一次 FlClash 稳定版和 [iCyrene093/mihomo 的 main-smart](https://github.com/iCyrene093/mihomo/tree/main-smart) 所指的提交。任一变化都会触发构建。单独发布 Rust 移植更新时递增 [`PORT_REVISION`](scripts/check_upstream.py)，同一客户端版本下依次生成第四段修订号。
2. 构建使用客户端锁定的 Concord 子模块，应用 [集成补丁](concord/integration.patch) 和 [Smart 的 Rust 实现](concord/smart)。构建时从固定的 Smart 提交提取 ASN、域名、端口和地区分类表。Go 侧新增算法需要单独移植。
3. 发布前核对 15 个安装包的名称、大小和 SHA-256，生成 `manifest.json` 和 `FlClash-<版本>-SHA256SUMS`。新版本产物未齐时保留为草稿。
4. 手动运行工作流可选择平台或强制重建。补建时选择 `all`，在 `resume_run` 中填入运行 ID（多个 ID 用逗号分隔），即可复用同一分支、同一版本和相同源码的有效产物。macOS 默认使用 Intel 构建机生成 Intel 和 Apple Silicon 两种安装包。打包前会检查 Tailscale 的 Go 依赖，失败后最多重试两次。

## Smart 上游变更提醒

每天北京时间 08:00，独立工作流会检查 iCyrene093/mihomo 的 `main-smart` 分支源码。Smart 推理、评分、统计、采集、隧道重试与退避实现或其他文件中的 Smart 配置相关代码发生变化时，会创建 GitHub Issue 并 @仓库所有者，提示人工评估及适配 Concord。提醒附带比较范围、目标提交和文件列表，同一目标提交仅提醒一次，关闭 Issue 后也不会重复提醒。

当前的 [Smart 适配基准](https://github.com/iCyrene093/mihomo/commit/8bd579896f77c7f4515eb0c2524ad0029c08a82c) 是 `8bd579896f77c7f4515eb0c2524ad0029c08a82c`。首次提醒以该提交为基准，后续从最近一次提醒的提交继续比较。分类表、注释或重构也可能触发提醒，需要人工判断是否影响算法。模型仍使用 vernesong 发布的 LightGBM-Model，模型文件单独更新不在本提醒范围内。

默认通知 `@iCyrene093`。Fork 后默认通知 Fork 所有者，也可通过仓库 Actions 变量 `SMART_NOTIFY_USER` 指定接收提醒的 GitHub 用户。邮件或推送的送达方式取决于接收者的 GitHub 通知设置。

## 致谢与许可

感谢 [FlClash](https://github.com/concord-net/FlClash)、[Concord](https://github.com/concord-net/concord)、[vernesong/mihomo](https://github.com/vernesong/mihomo)、[iCyrene093/mihomo](https://github.com/iCyrene093/mihomo) 和 [MetaCubeX/mihomo](https://github.com/MetaCubeX/mihomo)。

Smart 移植保留上游作者的版权，参见 [mihomo 的 GPLv3 许可](https://github.com/iCyrene093/mihomo/blob/8bd579896f77c7f4515eb0c2524ad0029c08a82c/LICENSE) 和 [Concord 的许可](https://github.com/concord-net/concord/blob/75f4014f32e149732979cf167485820199263400/LICENSE)。排序实现参考 Go 标准库，版权和 BSD 三条款许可见 [stable.rs](concord/smart/stable.rs)，并随应用分发于 `assets/data/Smart-Go-LICENSE.txt`。
