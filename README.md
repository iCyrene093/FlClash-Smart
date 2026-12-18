# FlClash-Smart

[![Sync & Build](https://github.com/iCyrene093/FlClash-Smart/actions/workflows/sync-and-build.yml/badge.svg)](https://github.com/iCyrene093/FlClash-Smart/actions/workflows/sync-and-build.yml)
[![Latest Release](https://img.shields.io/github/v/release/iCyrene093/FlClash-Smart?label=Release&color=blue)](https://github.com/iCyrene093/FlClash-Smart/releases/latest)

FlClash-Smart 在 [FlClash](https://github.com/concord-net/FlClash) 的 [Concord](https://github.com/concord-net/concord) 内核中用 Rust 实现了 **Smart 策略组**。从 **v0.9.6.1** 起，传统评分和 LightGBM 预测会根据连接质量更新节点权重。重启后可继续使用本地学习历史，TCP 和 UDP 独立选路。

[下载最新版本](https://github.com/iCyrene093/FlClash-Smart/releases/latest) · [查看发布记录](https://github.com/iCyrene093/FlClash-Smart/releases) · [查看构建状态](https://github.com/iCyrene093/FlClash-Smart/actions/workflows/sync-and-build.yml)

## 本仓库移植了哪些 Smart 算法

**主要变化是让真实连接的表现影响下一次选路。** 例如，两个节点测速接近，但其中一个访问某站点时首字节慢、经常失败。现在 Smart 可按目标学习这段历史，下一次重排候选时把它纳入评分。即使关闭 LightGBM，也会使用移植的传统评分。自动选择时，历史高分不能让不健康的节点优先。当所有节点都未通过探测时，内核按兜底顺序尝试连接。

算法参考 [vernesong/mihomo Smart 的 Go 实现](https://github.com/vernesong/mihomo/tree/1348c4d2dee81f6941443b3d8b8a78a602b3d89c/component/smart) 和 [策略组的选路代码](https://github.com/vernesong/mihomo/blob/1348c4d2dee81f6941443b3d8b8a78a602b3d89c/adapter/outboundgroup/smart.go)。本仓库将计算逻辑[移植为 Rust](concord/smart)，通过 [Concord 集成补丁](concord/integration.patch) 接入实际 TCP 拨号、UDP 会话和连接统计。客户端继续使用 FlClash 锁定的 Concord 内核。

### 与上游 Concord 的差别

对照版本为 FlClash v0.9.6 锁定的 [Concord `1a5fa602`](https://github.com/concord-net/concord/blob/1a5fa60285bc2a864a5cd539c55a81f13b31eba0/docs/compatibility.md)。该版本已支持 Smart 基础选路，[配置解析器](https://github.com/concord-net/concord/blob/1a5fa60285bc2a864a5cd539c55a81f13b31eba0/crates/config/src/group.rs) 会忽略模型、采集和 ASN 开关。

| 能力 | 上游 Concord 原生 Smart | 本仓库 v0.9.6.1 |
| --- | --- | --- |
| 节点排序 | 结合探测延迟、优先级和真实连接失败，按时间衰减 | 加入网页、交互、流媒体和传输四类传统评分。可启用 LightGBM，根据模型输出和优先级更新权重，再用指数移动平均平滑波动 |
| 实际连接质量 | 记录拨号、转发故障并临时剔除异常节点 | 区分建连与首个下载事件，统计上下行流量、峰值速率、持续时间和可归属的重传，分别用于评分和故障判断 |
| 目标与历史 | 按站点记忆可用节点 | 支持按规则、站点或 ASN 学习，共享网络可回退到站点。TCP、UDP 分开记忆和排序，重启后可恢复历史权重 |
| 故障恢复 | 节点级故障后尝试其他成员，支持手动选路 | TCP 先顺序尝试，再分批并发拨号。UDP 仅在建关联阶段重试。区分节点异常、站点拒绝和无响应，减少把局部问题扩大到整个规则的机会 |
| 模型与采集 | 不加载 LightGBM，也不生成训练样本 | 支持模型校验、热加载、损坏回退与可选的本地 CSV 采样。使用预训练模型不需要开启采集 |

**与 mihomo Smart 的对齐范围**　已移植特征编码、缩放、树推理、传统评分、权重更新、候选排序和故障反馈。Concord 继续使用自身的 DNS、协议栈、健康检查、任务调度及快照格式。并发获胜顺序、共享套接字统计和持久化细节可能不同。以上优势指相对该版 Concord 新增的选路依据和恢复能力，实际延迟和吞吐取决于节点与网络条件。

[启用 Smart](#启用-smart) · [网络请求与本地数据](#smart-的网络请求与本地数据) · [开发与复验](#开发与复验)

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
| `uselightgbm` | 启用模型推理。同一组、目标和节点共享连接统计，TCP、UDP 分别保存权重。累计两次结果后优先使用有效预测，缺省或推理失败时使用传统评分。 |
| `prefer-asn` | 按目标 ASN 汇总评分。共享网络或缺少 ASN 数据时按站点区分。 |
| `policy-priority` | 按节点名设置优先级系数，例如 `'香港:1.5;日本:1.2'`。系数越大，节点越优先。 |
| `lgbm-url` | 模型下载地址。默认使用配置中的链接，开启客户端的“覆写资源链接”后采用资源页设置。 |
| `lgbm-auto-update`、`lgbm-update-interval` | 控制自动更新和更新间隔。自动更新默认关闭，间隔默认 72 小时。 |

资源页的 **Smart → MODEL** 支持手动更新，“更新全部”也包含模型。内核每 30 秒检查本地模型变更，通过校验后热加载。模型不可用时继续使用基础选路逻辑，更新失败时保留内存中的有效模型。

传统评分识别网页、交互、流媒体和大流量传输。DNS、API、游戏等也参与模型的类别编码。内核按上游顺序准备 32 项输入，推理时根据模型元数据缩放。本次核对的官方模型使用前 30 项，另两项为出口地区与出口 ASN 哈希。模型要求超出支持范围的特征、顺序不匹配或缩放参数无效时，内核会拒绝加载。重启时若主文件缺失或损坏，内核会尝试从模型目录中的 `Model.bin.last-good` 恢复最近一次通过完整解析的版本。若更新后模型无效，资源页的下载状态和内核实际采用的模型可能不同。

`policy-priority` 影响冷启动顺序和学习时的权重，历史排序不会重复乘系数。冷节点按优先级、测速延迟及 `tolerance` 排序。每 10 分钟检查一次最近的测速记录，使用中位数绝对偏差、连续异常和延迟等级识别不稳定节点。健康检查、嵌套组和动态成员仍由 Concord 管理。手动指定的节点只要仍属于该组就优先使用，拨号失败不会自动取消手动选择。`max-failed-times` 为零时使用 5。

同一目标的 TCP 和 UDP 分开记忆获胜节点。缓存到期后先读旧候选，在后台刷新。自动切换和故障反馈只改变后续选路。为避免中断传输，本仓库保留已建立的连接，允许新旧出口短时并存。这一点与 mihomo Smart 主动关闭其他出口连接的处理不同。未固定目标的 TCP 最多选 10 个节点，前 3 轮依次拨号，之后最多 2 轮并发，每轮最多 5 个。单候选和已固定的目标按各自的重试规则处理。UDP 只在建立关联失败时重试，成功后复用 NAT 会话。组内尝试耗尽后，外部入站 Smart 流量在隧道层按 10 毫秒起的随机指数退避重新解析已匹配的策略，最多调用 10 次，共用 5 秒截止时间。不会重跑规则脚本或重放已经转发的应用数据。历史建连时间的 5 倍用于限定拨号时间，上限为对应传输的默认超时。

首个下载事件与拨号计时分开，速率来自 100 毫秒分桶。只有可取得专用 TCP 套接字且达到样本门槛的连接才读取重传计数。系统或协议无法提供时不更新累计丢包统计。反馈在有界队列上异步处理，过载时可能丢弃反馈。

### Smart 的网络请求与本地数据

- 内核通过节点依次尝试 Cloudflare Trace、ip.sb、ipwho.is 查询出口。成功后缓存 6 小时，失败后间隔至少 15 分钟重试。出口身份使用 IP 的 SHA-256 前 6 字节，节点出口记录保存地区、ASN 和身份摘要。
- 有主机名的外部 TCP 443 连接下载不足 0.03 MiB，或节点出口需复查时，可能通过该节点向目标的 `/robots.txt` 发送 HTTPS GET。每组每站点每分钟最多 6 次常规尝试，最多同时执行 4 个状态探测和 2 个出口探测。状态探测最多读取 4096 字节，根据响应可能访问该站点的 `/cdn-cgi/trace`。为限制后台请求范围，目标探测会排除 IP 字面量、单标签及常见本地域名。与参考实现的首次 Trace 跳转不同，所有探测只跟随同主机、同端口的 HTTPS 重定向，且不携带原始访问的凭据。
- 启用 `prefer-asn` 且 ASN 库可用时，缺少地址的外部域名可能通过内核规则 DNS 进行额外解析。该结果只用于分类。
- 关闭 CSV 采集不会关闭探测或本地学习。`smart-<指纹>.json` 可能包含域名、IP、规则和节点名。同一工作目录下相同策略组、静态端点和提供者来源的配置共享历史。每组保留至多 4096 条节点历史，过期时间 7 天。内核根据内存压力调整写入批量，定时及正常停止时也会尝试原子保存，整个快照上限 16 MiB。超限时优先保留各组最近使用的目标，预计算排序不跨重启复用。停止内核后可删除对应快照清除历史。

### 开发与复验

移植参考 [vernesong/mihomo 的 Smart 组件](https://github.com/vernesong/mihomo/tree/1348c4d2dee81f6941443b3d8b8a78a602b3d89c/component/smart)、[策略组](https://github.com/vernesong/mihomo/blob/1348c4d2dee81f6941443b3d8b8a78a602b3d89c/adapter/outboundgroup/smart.go) 和流量统计实现。保留上游作者的版权，参见 [mihomo 的 GPLv3 许可](https://github.com/vernesong/mihomo/blob/1348c4d2dee81f6941443b3d8b8a78a602b3d89c/LICENSE) 及 Concord 的 LICENSE。排序实现参考 Go 的 `sort.stable_func` 与 `symMerge_func`，版权和 BSD 三条款许可见 [stable.rs](concord/smart/stable.rs)，各平台随应用资源分发 `assets/data/Smart-Go-LICENSE.txt`。生产内核使用 Rust。Go 访问器只复制到测试临时目录。

在 Linux 安装 Git、Bash、curl、unzip、Python 3、Go 1.27.3 和 Concord 的 Rust、CMake、Clang 构建环境后，在本仓库根目录运行以下命令。

```bash
python -m unittest discover -s tests
python tests/parity/run.py --cache "$HOME/.cache/flclash-smart" --benchmark
```

可选的 `--benchmark` 会在差分通过后，用同一批 32 维原始特征分别测量 Go 和优化编译的 Rust 缩放与推理，轮次 0 为预热。脚本使用固定的 mihomo 提交和 Concord `1a5fa60285bc2a864a5cd539c55a81f13b31eba0`，校验官方模型 SHA-256，按固定种子和虚拟时钟生成参考事件。默认缓存包括 `mihomo-<提交>.zip`、`concord-<提交>.zip` 与 `Model.bin`，请只使用可信缓存。若官方模型有更新，用 `--model /绝对路径/Model.bin` 显式指定新版本，并核对输出的哈希。测试环境需要能访问上游仓库和依赖源，或提前备好缓存。

正常 CI 仍由 `prepare_source.sh` 检出客户端和子模块。离线复验补丁时，`FLCLASH_SOURCE` 可指向已展开且包含两个子模块的干净客户端绝对路径，`SMART_SOURCE` 可指向与 `SMART_COMMIT` 对应的 mihomo 源码绝对路径。脚本会直接修改指定客户端目录。资源和 CA 下载仍需联网。单独准备内核可运行下列命令。

```bash
export SMART_COMMIT=1348c4d2dee81f6941443b3d8b8a78a602b3d89c
bash scripts/prepare_concord.sh /path/to/clean/concord
cd /path/to/clean/concord
cargo test --locked -p concord-group -p concord-config -p concord-tunnel
cargo test --locked -p concord-engine --test e2e smart::
cargo test --locked -p concord-engine --test e2e smart_loopback_benchmark -- --ignored --nocapture
SMART_BENCH_JITTER=1 cargo test --locked -p concord-engine --test e2e smart_loopback_benchmark -- --ignored --nocapture
```

最后一条命令对本地 SOCKS 连接注入延迟。一般等待 3 毫秒，每 17 次改为等待 120 毫秒。该测试单独测量 Concord 的首字节耗时、吞吐、断流与恢复，不用于推断公网或其他内核的性能。

**对齐边界**　差分测试使用 Go 的真实计算、排序、响应分类、缓存和连接统计代码。目标选择用例还调用 Rust 的策略组解析路径。拨号失败用例调用 Go 的 DialContext 和 ListenPacketContext，按虚拟时钟分批，核对 Rust 候选排序、重试批次及缓存失效。并发批次内只比较参与的节点和次数，批次间逐次比较。外层退避调用上游 tunnel.retry，确定性等待逐项比较。Go 的全局随机源不能在调用点设置种子，因此另用 2048 条轨迹逐轮做双样本 KS 检验，统计量上限 0.09。Concord 的实际网络转发另由本地 SOCKS 集成测试覆盖。两端使用不同的调度器、DNS 和 TLS 实现，网络竞速、连接生命周期、健康检查与提供者刷新仍需在实际部署环境验证。Concord 使用自己的资源保护机制和独立的快照格式，不读取 mihomo 数据库。多路复用协议无法把共享套接字重传准确分配到单条流。

### 训练样本

`collectdata` 默认关闭。开启后，内核按 `sample-rate` 指定的比例将样本写入工作目录下的 `smart_weight_data.csv`。取值范围为 `0 < sample-rate ≤ 1`，默认 1。文件达到 `profile.smart-collector-size` 指定的上限后停止追加，默认 100 MiB。

**样本包含域名、IP、节点名等敏感信息。** 使用预训练模型无需开启采集。请妥善保管 CSV 文件。

## 自动构建与发布

1. 默认分支的 GitHub Actions 每天 UTC 00:00（北京时间 08:00）检查一次 FlClash 稳定版和 [vernesong/mihomo 的 Prerelease-Alpha](https://github.com/vernesong/mihomo/releases/tag/Prerelease-Alpha) 所指的提交。任一变化都会触发构建。单独发布 Rust 移植更新时递增 [`PORT_REVISION`](scripts/check_upstream.py)，同一客户端版本下依次生成第四段修订号。
2. 构建使用客户端锁定的 Concord 子模块，应用 [集成补丁](concord/integration.patch) 和 [Smart 的 Rust 实现](concord/smart)。构建时从固定的 Smart 提交提取 ASN、域名、端口和地区分类表。Go 侧新增算法需要单独移植。
3. 发布前核对 15 个安装包的名称、大小和 SHA-256，生成 `manifest.json` 和 `FlClash-<版本>-SHA256SUMS`。新版本产物未齐时保留为草稿。
4. 手动运行工作流可选择平台或强制重建。补建时选择 `all`，在 `resume_run` 中填入运行 ID（多个 ID 用逗号分隔），即可复用同一分支、同一版本和相同源码的有效产物。macOS 默认使用 Intel 构建机分别构建 x64 和 arm64，避开 Apple Silicon 构建机容量不足的问题。将 `macos_arm_runner` 设为 `macos-15` 可原生构建 arm64。

感谢 [FlClash](https://github.com/concord-net/FlClash)、[Concord](https://github.com/concord-net/concord)、[vernesong/mihomo](https://github.com/vernesong/mihomo) 和 [MetaCubeX/mihomo](https://github.com/MetaCubeX/mihomo)。

## Smart 上游变更提醒

每天北京时间 08:00，独立工作流会检查 vernesong/mihomo 的 `Prerelease-Alpha` 发布源码。Smart 推理、评分、统计、采集、隧道重试与退避实现或其他文件中的 Smart 配置相关代码发生变化时，会创建 GitHub Issue 并 @仓库所有者，提示人工评估及适配 Concord。提醒附带比较范围、目标提交和文件列表，同一目标提交仅提醒一次，关闭 Issue 后也不会重复提醒。

v0.9.6.1 复核的 [Smart 适配基准](https://github.com/vernesong/mihomo/commit/1348c4d2dee81f6941443b3d8b8a78a602b3d89c) 是 `1348c4d2dee81f6941443b3d8b8a78a602b3d89c`。差分测试与首次变更提醒共用 [`SMART_BASELINE`](scripts/check_upstream.py)，后续从最近一次提醒的提交继续比较。分类表、注释或重构也可能触发提醒，需要人工判断是否影响算法。模型文件单独更新不在本提醒范围内。

默认通知 `@iCyrene093`。Fork 后默认通知 Fork 所有者，也可通过仓库 Actions 变量 `SMART_NOTIFY_USER` 指定接收提醒的 GitHub 用户。邮件或推送的送达方式取决于接收者的 GitHub 通知设置。
