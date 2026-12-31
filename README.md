# CPR 账号周额度快照

`huwei.weekly-quota` 为 CPR v3.69.1 提供两个只读 HTTP 接口。使用同一个专用令牌，可以分别查询所有 OpenAI（Codex）和 xAI（Grok）账号已保存的主周额度，以及所有账号分组的 Fast 策略。停用和凭据异常的账号也会返回。插件仅包含服务端程序。

## 安装与配置

1. 在 Linux x86_64 宿主上使用 `dist/packages/huwei.weekly-quota-0.3.0-x86_64-unknown-linux-gnu.tar.gz`。随包的二进制需要 glibc 2.34 或更新版本。在插件项目根目录校验文件。

   ```sh
   (cd dist/packages && sha256sum -c huwei.weekly-quota-0.3.0-x86_64-unknown-linux-gnu.tar.gz.sha256)
   ```

2. 在 CPR 的「插件管理」中选择安装、上传包并预检。核对发布者 `huwei`、名称「账号周额度快照」、版本、平台和摘要，确认来源后接受完整信任。插件进程与宿主使用相同的系统身份，宿主不提供安全沙箱。
3. 首次安装会自动启用。保留唯一的 `http` 绑定、空范围和 `reject` 失败策略。检查路径只有 `/v1/accounts/weekly-quota` 和 `/v1/account-groups/fast-mode`。普通配置保持 `{}`。尚未设置令牌时，启用中的接口返回 401。
4. 在安全环境生成一个新令牌，例如在关闭终端录制和命令跟踪后运行 `openssl rand -hex 32 | sed 's/^/wq_/'`。格式为 `wq_` 加 64 个小写十六进制字符。将完整值填入插件「设置」的敏感字段「周额度和分组策略只读令牌」并保存，确认实例正在运行。使用宿主管理 API 时只写 `secrets.readToken`，不得放进 `configuration`。
5. 令牌持有者可以读取全部账号的名称、邮箱和额度快照，以及所有分组的 ID、名称、启用状态和 Fast 策略。升级到 v0.3.0 前请确认原令牌持有者也获准查看分组。仅向获准读取这些信息的调用方提供令牌，远程调用使用 HTTPS。保持宿主原始请求转储关闭，避免代理和调用方记录认证头或响应正文。令牌不能复用管理员密码、登录会话或推理凭据。CPR 允许自定义 Client Key，切勿把此值另行注册为 Client Key。

轮换时生成新值并替换同一敏感字段。确认新配置已运行后，用新值验证 200、旧值验证 401。已在执行的请求可能继续使用原配置。设置留空会保留旧值，要撤销访问，请选择「清除」并保存。清除后保持实例启用即可继续返回 401。

## 接口与脱敏示例

```http
GET /v1/accounts/weekly-quota HTTP/1.1
Host: gateway.example.invalid
Authorization: Bearer <插件专用只读令牌>
```

只传一个 Authorization 头。路径区分大小写，尾斜杠、子路径及百分号转义形式均不匹配。查询参数不参与匹配，也不触发刷新。宿主在原生路由鉴权前调用此中间件，插件每次先认证，再读取缓存或调用宿主。

| HTTP 状态 | 含义 |
| --- | --- |
| 200 | 直接返回 JSON 对象。周额度返回 `accounts`，分组策略返回 `groups`。无记录时对应数组为空 |
| 401 | 令牌未设置、缺失、重复或无效。管理员会话和推理 Key 均不授予读取权限 |
| 405 | 已通过认证，方法不是 GET。响应头为 `Allow: GET` |
| 503 | 无法取得完整账号列表或同一配置版本的分组列表。周额度接口复用失败结果 1 秒 |

两个接口均返回 `Cache-Control: no-store`。使用相同请求头调用 `GET /v1/account-groups/fast-mode` 可获得分组配置。

```json
{
  "groups": [
    { "id": "grp_sample", "name": "主力组", "enabled": true, "fastMode": "enabled" }
  ]
}
```

`enabled` 表示分组是否启用。停用组保留原策略，但不参与档位选择。`fastMode` 的四种取值为 `default`（跟随客户端）、`disabled`（禁用加速）、`enabled`（强制 Fast）和 `ultrafast`（强制 Ultrafast）。这些值表示分组配置。单次请求的最终档位还受所选账号、模型和多组策略合并等因素影响。

分组接口用宿主签发的插件身份分页读取 `GET /api/admin/account-groups`，不转发调用方的请求头、参数或正文。该管理查询会汇总分组费用，插件只保留上述四个字段。相同配置版本复用已读结果。分页期间配置变更时返回 503，不返回部分分组。

以下为 `GET /v1/accounts/weekly-quota` 的成功响应示例。

```json
{
  "accounts": [
    {
      "id": "acct_sample1",
      "provider": "openai",
      "name": "主力开发",
      "email": "sample@example.invalid",
      "plan": "pro",
      "enabled": true,
      "credentialState": "ready",
      "limitReached": false,
      "weekly": {
        "usedPercent": 18,
        "resetAtMs": 1893888000000,
        "observedAtMs": 1893456000000
      }
    },
    {
      "id": "acct_sample2",
      "provider": "xai",
      "name": "备用",
      "email": null,
      "plan": null,
      "enabled": false,
      "credentialState": "expired",
      "limitReached": null,
      "weekly": null
    }
  ]
}
```

- 用稳定的 `id` 识别账号。列表顺序、`name` 和 `email` 都可能变化。提供方为 `openai` 或 `xai`，`plan` 可以为 null。
- `name` 保留宿主设置的账号名称。`email` 原样返回宿主已保存的邮箱，缺失时显式返回 `null`。两个字段互不替代，调用方自行决定展示和回退方式。
- `enabled` 和 `credentialState` 分别来自宿主的启用与凭据状态。`limitReached` 是宿主返回的账号级触顶标志，不能据此判断单个窗口是否耗尽或账号是否可用于推理。单个账号的额度回调失败时保留该账号，`limitReached` 和 `weekly` 都为 null。
- 找不到主周窗口时 `weekly` 为 null。Codex 只选 `codex` 桶中宿主认定的周窗口（574560 至 635040 秒），不按主次槽位猜测。Grok 只选 `USAGE_PERIOD_TYPE_WEEKLY` 账期。5 小时、日、月和附加额度都不替代周额度。
- 窗口存在时三个字段各自可为 null，表示未知。`usedPercent` 是已用百分比，支持小数。18 表示剩余 82%，0 表示已用为零。接口不提供订阅到期时间。
- `resetAtMs` 和 `observedAtMs` 是 Unix 毫秒，分别表示窗口重置时间和宿主观测时间。Grok 的重置时间来自周账期结束时间。已过重置时间的观测照原值返回，即使账号已启用且凭据为 `ready`，也不能据此推断新周期用量。
- 每个插件进程将周额度响应复用 5 秒，过期后的并发请求共用一次读取。缓存时间不会替代观测时间。账号和额度分次读取，期间宿主状态可能变化。调用方轮询无法使宿主更新观测。

## 构建与验证

本项目使用 Rust 1.99.1、Bash 和 Python 3。SDK 0.1.0 固定到 CPR fork 的 `d0867b88f2a8688d489544b9d9b218e077a7d02a`，清单 v2、进程协议 v7、HTTP 中间件 v6。仅声明兼容 3.69.1。在项目根目录执行以下命令，用同一提交构建 CLI 和测试宿主。首次解析依赖需要可访问对应 Git 仓库及 Cargo 依赖。

```bash
set -euo pipefail
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked

rev=d0867b88f2a8688d489544b9d9b218e077a7d02a
cpr=$(mktemp -d)
git -C ../codex-proxy-rs archive "$rev" | tar -x -C "$cpr"
(
  cd "$cpr/backend"
  CPR_VERSION=3.69.1 CPR_GIT_SHA="$rev" CARGO_PROFILE_DEV_DEBUG=0 \
    cargo build --locked -p codex-proxy-plugin-cli -p codex-proxy-rs
)
export CPR_PLUGIN="$cpr/backend/target/debug/cpr-plugin"
scripts/package.sh
```

[打包脚本](scripts/package.sh) 构建 Linux x86_64 release 程序，调用宿主 CLI，随后[核验](tests/package.py)归档成员、可执行位、摘要、声明和实际二进制。安装包和 SHA-256 文件位于 `dist/packages/`。

要在本机复现整包测试，请先准备 Docker 和本地镜像 `postgres:18-bookworm`、`redis:8-alpine`、`python:3.10-slim`（Debian trixie），在同一终端继续执行。

```bash
tests/host.sh "$cpr/backend/target/debug/codex-proxy-rs" \
  dist/packages/huwei.weekly-quota-0.3.0-x86_64-unknown-linux-gnu.tar.gz
```

[验收脚本](tests/host.sh) 在无外网、无对外端口的回环网络启动临时服务，结束时移除测试容器和匿名卷。仅[测试夹具](tests/accounts.sql)直接写入隔离数据库。周额度接口从 `host.auth.list` 获取非秘密账号投影，逐账号调用 SDK 的 `quota_details`，不读原始凭据，不查询历史用量、预测或个人资料，也不刷新上游额度。

[整包测试](tests/host.py) 在 3 个 Codex 和 2 个 Grok 模拟账号上分段重置并读取 `pg_stat_statements`。拒绝请求、冷读、命中和过期并发分别计数。周额度查询只允许读取账号、分组、代理和当前设置，检查每轮额度读取次数，任何历史统计查询都会导致测试失败。HTTP 模拟服务统计请求，固定的上游 HTTPS 域名映射到回环地址并统计连接尝试。延迟按本机 HTTP 请求发起至读完响应计算。启动、安装、配置发布和独立的模拟推理对照不计入快照测量。分组测试单独验证四种策略、停用组、跨页读取、配置变更后刷新和缓存命中。测试结束后可删除本次生成的临时目录 `$cpr`。
