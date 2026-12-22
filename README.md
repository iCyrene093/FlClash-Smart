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

[客户端 v0.9.7](https://github.com/concord-net/FlClash/releases/tag/v0.9.7) 由 Concord 合成配置。客户端保留订阅的入站信任限制，脚本、订阅限制和用户覆盖生效后再确定端口。应用成功后，客户端从合成报告读取资源设置，从内核运行状态读取实际绑定的代理端口。预览配置不会切换系统代理。

- 客户端混合端口留空或为 0 表示跟随本地配置或已信任的订阅。未信任订阅的代理端口和局域网监听设置会被移除，客户端设置仍可生效。配置显式指定 `mixed-port: 0` 会关闭混合监听，此时可以使用独立的 HTTP `port`。如果两者均未设置，默认使用 7890，已被 SOCKS、redir 或 tproxy 占用时不会抢占。
- TCP 和 UDP 的选路缓存按目标主机、规则、端口和网络类型区分。重试切换节点后按新出口计算直连状态。UDP 收到回复后正常过期不会被当成拨号失败。
- 同一轮拨号中有其他成员连通时，Smart 才会把拨号失败计入评分，减少本地断网造成的误判。集中失败或切网时，会撤销近期的部分排除记录，已计入的评分仍会保留。首次读取旧版学习记录时，会清除可能误记的排除项、低权重和从未成功的记录，部分节点需要重新学习。
- 站点探测被拒绝或没有应答时，内核会请其他节点访问同一地址作对照，最多三个，只有站点对其他节点正常应答，才会避开原节点。如果所有节点都被拒绝，说明是站点自身的规则，内核暂停探测该站点 10 至 30 分钟，不排除任何节点。
- 某站点经某节点始终没有回复时，该节点对这个站点排到最后，直到其他节点得到回复。之后按 15 分钟、4 小时、24 小时逐级延长避开时间，该节点重新得到回复即恢复。这条规则不受故障节点数量和访问频率限制。正在正常使用的节点偶尔丢失一次回复不会切换。站点整体故障时，各节点轮流尝试，不长期排除任何节点。
- 连续 50 个 TCP 连接失败、间隔不超过 2 秒且没有任何回复时，Smart 仍先按本地断网处理，不记录故障，同时每秒最多抽 2 个连接试探其他节点，试探结果不影响评分和固定出口。原节点恢复回复即结束试探，出口保持不变。其他节点先后两轮得到回复、原节点仍全部失败时，才判定原节点故障，按 2 分钟、15 分钟、4 小时、24 小时逐级避开。
- 443 以外的端口按客户端首个数据包识别协议。TLS 握手和 HTTP 请求发出后，服务器不回复就关闭连接，或 TLS 超过 4 秒、HTTP 超过 8 秒仍无回复，同样按上述规则处理。客户端等到这个时间后放弃，无论正常关闭还是重置连接，都立即计入，不等节点一侧关闭，因此节点不转发也不回应关闭时同样会换节点。上传超过 64 KB 仍无回复时不计入，避免将中途取消的上传记为故障。内核自身经 Smart 组访问 DNS 服务器时，不论端口、用域名还是 IP 填写，超过 2 秒无回复即计入。SSH 等其他协议不判断。
- DoH 查询超时后丢弃所用的 HTTP/2 连接，下次查询重新建立，不再等待心跳检测发现连接失效。
- 多个请求共用一条节点连接的协议，包括 gRPC、XHTTP 连接复用、smux、yamux、h2mux、Hysteria、Hysteria2、TUIC、ShadowQUIC、mieru、SSH 和 MASQUE 的 HTTP/3 方式，发出请求后 5 秒内收不到节点的任何数据时，新请求改用另一条连接，适用于路由器丢失连接记录、设备睡眠唤醒或线路中途被阻断。旧连接上的请求不会被切断，收到数据后可继续使用，也不额外发送心跳。目标站点自身无响应时，只会多建立连接，不影响其他请求。AnyTLS 不再把尚未得到回应的连接分配给新请求。DoT 在复用的连接上查询超时后，会丢弃其余空闲连接。DoQ 和 DoH3 同样按 5 秒判断。
- 上述规则同样用于 UDP 53、443 和 853 端口的会话，与 TCP 分开记录。健康检查地址对所有节点都失败时规则仍然生效。Smart 组内嵌套 Smart 组时，先由内层组换节点，内层没有可换的节点后外层才换组。
- 某站点原本能正常返回内容，之后经同一节点连续 3 次在响应中途断开时，也会改用其他节点。如果连续换了 6 次仍不见好转，说明多半是站点自身的行为，之后每天最多再换一次，直到有连续 20 次完整响应。
- 某节点先后有 3 个不同站点没有回复，期间没有任何回复时，访问其他新站点也会把它排到最后，适用于能连接、健康检查正常但实际不转发流量的节点。避开时间依次为 2 分钟、15 分钟、4 小时、24 小时，任意一次回复即恢复。原本能经该节点正常访问的站点不受影响，仍按各自的记录判断。整个组同时没有回复时，先按本地断网处理，5 分钟内不调整顺序。
- 内核确认某节点访问特定站点异常后，即使记住了该节点，新连接也会优先尝试其他可用节点。手动选择仍优先。
- 同一客户端的 UDP 源端口经同一路径进入 Smart 组时，访问多个目标会尽量沿用同一出口。切网、手动改选或出口 5 秒内没有回复时，新目标可以重新选路。已有回复的出口如果被健康检查或故障记录判定失效，且该端口连续 5 秒只发不收，新目标也会改用其他可用节点。向 UDP 53 或 443 端口发送数据后，如果会话持续至少 2 秒且结束时仍无回复，接下来 30 秒内访问该目标会优先尝试其他可用节点。
- 首次使用默认关闭局域网访问。系统代理优先使用能从 `127.0.0.1` 访问的混合端口，其次使用独立 HTTP 端口。绑定失败的端口不会交给系统代理。独立 HTTP 端口只提供 HTTP 代理和 HTTPS 隧道，桌面客户端不会将它配置为 SOCKS 端口。Android 在建立 VPN 前读取监听结果，运行中改变端口后请按提示重启 VPN。生效配置明确写有 `ipv6: false` 时，建立 VPN 时不接管 IPv6，应用会直接改用 IPv4。
- 桌面端虚拟网卡授权或启动失败时，首页会标明未生效。如果系统代理也没有开启，提示会说明流量未经过代理，点按即可开启系统代理。保存的开关不会被改动。
- 如果两个端口均不可用，客户端停用系统代理并保留原有偏好。为让订阅和资源下载继续经过内核，运行中的客户端会使用只绑定 `127.0.0.1` 的临时 HTTP 入口，要求本机应用凭据。该入口不会提供给系统代理或局域网，常规 HTTP 入口恢复或服务停止后关闭。
- 嵌套 Smart 组先尝试内层的其他成员，再尝试外层备选。手动指定的组不会自动改选。切换网络时清除自动选路缓存，保留手动选择与历史权重，即使刚重载同一配置，旧连接的迟到反馈和重试失败也不会重新固定旧出口或清除新出口。
- TCP 中继或 TUN 协议栈确认错误来自客户端时，仍结算连接流量，跳过本次关闭样本，避免将客户端断开记为节点失败，上述已等够时间仍无回复的情况除外。TCP 连接收到过回复，且最后一次下载后已闲置至少 5 秒，或客户端已先关闭时，随后被重置不计入成功或失败，也不触发站点探测，例如设备休眠后空闲连接一起断开。响应中途被重置、收到回复前被重置、超时和协议错误仍计为节点失败。域名 TCP 重试可复用匹配的目标键，每次重新读取节点状态和拨号预算。重试次数耗尽或退避后已无时间重拨时，直接返回失败。
- 配置编辑器从适配后的内核生成字段表，分别在顶层、`profile` 和 Smart 组中提供对应的配置项。
- 可运行 `python tests/parity/run.py` 对照固定提交的 Go 和 Rust 结果。`--benchmark` 额外测量模型推理耗时，无法据此判断端到端连接性能。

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
