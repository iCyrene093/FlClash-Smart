# FlClash-Smart

[![Sync & Build](https://github.com/iCyrene093/FlClash-Smart/actions/workflows/sync-and-build.yml/badge.svg)](https://github.com/iCyrene093/FlClash-Smart/actions/workflows/sync-and-build.yml)
[![Latest Release](https://img.shields.io/github/v/release/iCyrene093/FlClash-Smart?label=Release&color=blue)](https://github.com/iCyrene093/FlClash-Smart/releases/latest)

FlClash-Smart 将 mihomo Smart 的选路算法移植到 FlClash 的 Concord 内核。两个节点测速接近时，Smart 会参考你实际访问网站时的响应速度和连接成功率，优先选用表现更好的节点。

## 下载与升级

[下载最新版本](https://github.com/iCyrene093/FlClash-Smart/releases/latest) · [发布记录](https://github.com/iCyrene093/FlClash-Smart/releases) · [构建状态](https://github.com/iCyrene093/FlClash-Smart/actions/workflows/sync-and-build.yml)

各平台均内置内核、评分模型和 ASN 数据库，应用内更新来自本仓库。以 `0.9.7.3` 为例，`0.9.7` 是 FlClash 稳定版号，末位 `3` 是本仓库的修订号。

| 平台 | 架构 | 安装包 |
| --- | --- | --- |
| Android | arm64、armv7、amd64 | APK，多数手机选 arm64 |
| Windows | amd64、arm64 | `setup.exe` 安装版或 `portable.zip` 便携版 |
| macOS | amd64（Intel）、arm64（Apple Silicon） | DMG |
| Linux | amd64、arm64 | DEB、RPM 或 AppImage |

**Windows 升级请使用完整安装包或解压整个便携包。** 单独替换程序可能导致内核与配套文件校验失败。

## 快速开始

在 `proxy-groups` 中将正在使用的自动测速组从 `type: url-test` 改为 `type: smart`。组名、节点、订阅来源和分流规则都不用改。

默认使用传统评分。想用内置 LightGBM 模型，再按相同缩进加上第二行。

```yaml
type: smart
uselightgbm: true
```

保存并重新加载配置即可。两种评分都无需开启训练数据采集。

**只有新连接会自动换节点。** 手动指定节点后，即使连接失败也不会自动更换。取消指定即可恢复自动选择。

## 与上游 Concord 的区别

对照 [FlClash v0.9.7](https://github.com/concord-net/FlClash/releases/tag/v0.9.7) 使用的 [Concord `75f4014f`](https://github.com/concord-net/concord/blob/75f4014f32e149732979cf167485820199263400/docs/compatibility.md)。

| 功能 | 上游 Concord | FlClash-Smart |
| --- | --- | --- |
| 节点排序 | 参考测速、优先级和连接失败记录 | 还会考虑首次响应、传输速度和连接时长，可启用模型评分 |
| 使用记录 | 按站点记住节点和连接耗时 | 可按规则、站点或目标所属网络学习，重启后保留评分 |
| 连接失败 | 尝试其他节点 | 必要时同时尝试多个节点建立 TCP 连接，限制重试次数和等待时间 |
| 模型与采集 | [忽略模型和采集设置](https://github.com/concord-net/concord/blob/75f4014f32e149732979cf167485820199263400/crates/config/src/group.rs) | 支持更新模型，可在本地采集训练数据 |

TCP 和 UDP 分别选择节点和保存评分，但共享部分连接统计。实际速度取决于节点和网络状况。

## FlClash v0.9.7 适配说明

以下是从上游 v0.9.7 到本仓库 v0.9.7.3 的主要改动。仅查看本次更新，请参阅 [v0.9.7.3 发布说明](https://github.com/iCyrene093/FlClash-Smart/releases/tag/v0.9.7.3)。

### 连接与切换节点

- **测速正常，网页却打不开**　以前可能反复选中同一节点。现在网站迟迟不回复或多次加载中断时，Smart 会为该网站换节点，优先在同一子组内重试。
- **网站拒绝检测**　以前一次拒绝就可能导致出口 IP 改变。现在会通过其他节点做对比，若都被拒绝就暂停检测。
- **短暂断网或切网**　以前正常节点可能被长期排除。现在会对比其他节点能否连通，切网后也会忽略旧连接的结果。
- **取消请求或唤醒设备**　以前闲置连接断开也可能让节点被扣分。现在会检查哪一方断开、之前是否收到回复，减少误判。
- **网页一直加载**　部分协议会让新请求反复使用已失效的连接。现在请求持续无回应时，后续请求会改走其他连接。域名查询超时后也会重建失效的连接。
- **游戏和语音**　以前连接不同服务器时可能频繁更换出口 IP。现在尽量沿用有回复的节点，失效后再换。
- **WARP 等 MASQUE 节点**　以前，UDP 连接空闲几秒后再发包，回复还没到，内核就可能断开连接。现在会保留仍在工作的连接。线路失效时，新连接会先避开它，已有连接可能要等约 30 秒才会因空闲超时结束。
- **Smart 节点评分**　以前，一条异常记录可能让所有 Smart 组停止更新评分。现在会跳过这条记录，其他记录继续参与评分，无需重启内核。

首次读取旧版记录时，Smart 会清理可能误记的故障，部分节点需要重新积累使用记录。

### 订阅更新与代理设置

- **启动代理**　以前端口未就绪时，订阅更新可能立即失败。现在应用最多等待 5 秒。系统代理优先用混合端口，不可用时改用 HTTP 端口。
- **更新订阅**　重新加载同一份配置失败时，应用会提示错误，并沿用上次可用的配置，保留现有连接。切换到另一份配置、撤销入站信任或减少 Tailscale 开放端口时，若新配置无法使用，会停止转发，避免继续沿用旧权限。
- **桌面端恢复代理**　Windows、macOS 和 Linux 上，内核意外退出后，应用会在约 1 秒后尝试重启并恢复代理。启动失败时会逐步延长重试间隔，最多连续尝试 10 次。若内核已启动但配置无法应用，需先修正配置。
- **桌面端设置**　虚拟网卡（TUN）启动失败时，首页会提示未生效。若系统代理也没开，可点提示开启。Windows 复制的代理命令可直接在 PowerShell 中执行。
- **Android 系统代理**　开启 VPN 的“系统代理”后，如果切换配置或更新订阅使 VPN 仍指向已关闭的旧端口，FlClash 会自动重启一次 VPN，期间连接会短暂中断。若应用在后台，回到前台后才会重启。5 秒后仍未生效时，再按提示手动重启。
- **Android IPv6**　以前关闭 IPv6 后，VPN 仍可能接管这类连接，导致应用刚连上就断开。现在会按设置跳过这些连接。

<details>
<summary>混合端口填 0 是什么意思？</summary>

- 客户端留空或填 `0` 表示跟随本地配置或已信任的订阅。首次使用默认关闭局域网访问，未信任的订阅不能更改代理端口或开启局域网访问。
- 配置文件中写 `mixed-port: 0` 会关闭混合端口，仍可用 `port` 单独设置 HTTP 端口。两项都没设置时默认尝试 `7890`，不会抢占配置中其他服务已用的端口。
- 两个端口都不可用时，系统代理会暂停，原设置会保留。应用仍可通过仅限本机、需要认证的临时端口更新订阅和资源。

</details>

## Smart 配置与隐私

<details>
<summary>配置示例（按目标所属网络选节点、自动更新模型）</summary>

请在分流规则中引用 `Smart` 组。已有 `profile` 或 `proxy-groups` 时，把对应内容合并进去。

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

以下选项可在配置编辑器中设置。

| 组内设置 | 作用 |
| --- | --- |
| `uselightgbm` | 设为 `true` 后，组内单个节点对同一目标累计两次有效记录即可使用模型评分。模型不可用时改用传统评分。 |
| `prefer-asn` | 对范围较大的规则，优先按目标所属网络（ASN）学习。遇到共享网络或缺少 ASN 数据时可按站点区分。 |
| `policy-priority` | 按节点名调整优先级，如 `'香港:1.5;日本:1.2'`。系数越大越优先，调低系数本身不会排除正常节点。 |
| `url`、`interval` | 测速地址和间隔（秒）。默认按需测速，组闲置时可能跳过本轮检查。 |

### 模型与资源更新

- **手动更新**　在资源页选择 **Smart → MODEL**，或使用“更新全部”。多次更新会排队，失败时尽量保留上次可用的模型。
- **定期更新**　默认关闭。在配置顶层设置 `lgbm-auto-update: true` 开启，`lgbm-update-interval` 默认 72 小时。**即使关闭定期更新，启用模型后发现文件缺失或损坏，仍会尝试下载。**
- **下载地址**　顶层 `lgbm-url` 指定模型地址，开启“覆写资源链接”后以资源页为准。GEO 数据库默认走 `v6.gh-proxy.org` 镜像。通过该镜像下载 GitHub 文件失败时会改用原地址，包括自定义的同类链接。

### 网络请求与本地数据

- **出口查询**　Smart 可能访问 Cloudflare Trace、ip.sb 和 ipwho.is。组内有直连成员时，部分查询和站点检测可能走直连。
- **站点检测**　可能访问目标网站的 `/robots.txt` 或 `/cdn-cgi/trace`，不携带原请求的登录凭据。对比检测最多另选三个代理节点，排除直连节点和可能直连的子组。
- **域名查询**　启用 `prefer-asn` 后可能额外查询域名，最多等 1 秒。超时后暂停这类查询约 30 秒，切网可提前恢复。
- **学习记录**　工作目录中的 `smart-<指纹>.json` 可能包含域名、IP、规则和节点名。节点评分自上次更新起保留约 7 天，容量不足时可能提前清理。故障记录另有期限。要清除历史，请先停止内核，再删除对应文件。
- **训练数据**　`collectdata` 默认关闭，不影响学习和检测。开启后，工作目录中的 `smart_weight_data.csv` 可能记录域名、IP 和节点名。`sample-rate` 大于 0 且不超过 1，默认 `1`（全部采集），`0.1` 表示约 10%。文件达到 `profile.smart-collector-size` 上限后停止写入，默认 100 MiB。

## 构建与发布

<details>
<summary>维护者说明（上游同步、发布和补建）</summary>

- **自动构建**　每天北京时间 08:00 检查 FlClash 稳定版。发现新的兼容版本或本仓库递增 [`PORT_REVISION`](scripts/check_upstream.py) 时自动构建。
- **源码同步**　构建采用客户端指定的 Concord，应用[集成补丁](concord/integration.patch)和 [Smart 的 Rust 实现](concord/smart)。新版本的分类表取自已审核的 GoKernelSmart 提交，重建同一版本时沿用原提交。算法参考 [Smart 实现](https://github.com/iCyrene093/GoKernelSmart/tree/8bd579896f77c7f4515eb0c2524ad0029c08a82c/component/smart)和[选路代码](https://github.com/iCyrene093/GoKernelSmart/blob/8bd579896f77c7f4515eb0c2524ad0029c08a82c/adapter/outboundgroup/smart.go)，新算法仍需手动移植。
- **发布**　校验 15 个安装包的名称、大小和 SHA-256，生成 `manifest.json` 和校验清单。单独构建部分平台时，新版本未集齐安装包会保留为草稿。构建任务失败时会跳过发布。
- **补建**　手动运行发布工作流时选择 `all`，在 `resume_run` 填入历史运行 ID，多个用逗号分隔。仅复用同分支、同版本、源码检查通过且未过期的产物。修改内核或源码生成脚本后需完整重建。
- **变更提醒**　每天检查 [GoKernelSmart 的 main-smart 分支](https://github.com/iCyrene093/GoKernelSmart/tree/main-smart)。发现新的分支提交时只发 Issue 提醒，注明是否检测到 Smart 相关改动，不触发构建。每个目标提交最多提醒一次，默认通知仓库所有者，可用 Actions 变量 `SMART_NOTIFY_USER` 指定接收人。

</details>

## 致谢与许可

感谢 [FlClash](https://github.com/concord-net/FlClash)、[Concord](https://github.com/concord-net/concord)、[vernesong/mihomo](https://github.com/vernesong/mihomo)、[iCyrene093/GoKernelSmart](https://github.com/iCyrene093/GoKernelSmart) 和 [MetaCubeX/mihomo](https://github.com/MetaCubeX/mihomo)。

Smart 移植保留上游作者的版权，参见 [GoKernelSmart 的 GPLv3 许可](https://github.com/iCyrene093/GoKernelSmart/blob/8bd579896f77c7f4515eb0c2524ad0029c08a82c/LICENSE) 和 [Concord 的许可](https://github.com/concord-net/concord/blob/75f4014f32e149732979cf167485820199263400/LICENSE)。排序实现参考 Go 标准库，版权和 BSD 三条款许可见 [stable.rs](concord/smart/stable.rs)，并随应用分发于 `assets/data/Smart-Go-LICENSE.txt`。
