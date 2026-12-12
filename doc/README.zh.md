# DFRelay

DFRelay 是一个面向 Linux 与 macOS 的终端 TUI 代理管理器。它以外部进程方式运行官方
[sing-box](https://github.com/SagerNet/sing-box)，默认在本机回环地址提供 HTTP/SOCKS
二合一代理。

**DFRelay 不是 VPN，不提供 TUN、系统代理、GUI/Web 界面或远程控制。**

[English](../README.md) | 中文 | [فارسی](README.fa.md) | [Русский](README.ru.md) | [العربية](README.ar.md) | [Español](README.es.md)

## 功能

- 回环 HTTP/SOCKS 二合一代理（`127.0.0.1:12000`，IPv6 可用时同时监听
  `[::1]:12000`）；可选局域网访问与 HTTP/SOCKS 认证。
- 订阅支持 Clash/Mihomo YAML、Base64 URI 列表、sing-box JSON 与纯 URI；
  支持延迟自动选路、关键词过滤、手动切换和失败节点恢复。
- 无人值守保护：最后验证可用的 LKG 节点快照、启动 Clash API 与 mixed 代理
  canary、订阅异常骤降二次确认、永不停止的低频重启重试，以及供外部监控
  使用的 `dfr status --json`。
- TUI 展示网速、连接数、当前节点、本机/代理 IP，支持按级别与 app/sing-box
  来源过滤日志，并提供 sing-box 管理弹窗。
- 界面支持中文、英文、波斯语、俄语、阿拉伯语、西班牙语，按 `L` 打开语言选择弹窗切换。
- 无界面 daemon 可由 systemd/launchd/OpenRC 托管；TUI 只是客户端，不负责 daemon 生命周期。
- 内存占用低：常驻通常约 31 MB（不含 TUI，`dfr` 3–4 MB、sing-box 26–28 MB）；实际随平台与节点数变化。
- sing-box 更新仍由信息弹窗手动触发；DFRelay 自身不提供应用内更新检查，
  升级时重新执行 `install.sh` 覆盖安装。

## 安装

```bash
curl -fsSL https://raw.githubusercontent.com/fynhq/dfrelay/main/install.sh | sh
```

脚本下载最新发布包，用 `SHA256SUMS` 校验后原位安装或升级 `dfr`。脚本不会调用
`sudo`：目标目录不可写时，请用 `sudo` 重新执行。

`dfr` 是短命令名，可能与其他工具冲突；用 `dfr --version` 或完整路径确认。

## 使用

```bash
dfr                 # 连接 TUI；daemon 必须已经运行
dfr start           # 后台启动 ad-hoc daemon，或启动已配置的系统服务
dfr stop            # 停止 ad-hoc daemon，或停止已配置的系统服务
dfr restart         # 重启 ad-hoc daemon，或重启已配置的系统服务
dfr status          # 查看模式、代理状态、数据面健康、当前节点和监听地址
dfr status --json   # 稳定的机器可读状态，供外部监控
dfr serve           # 前台运行 daemon，供 systemd/launchd 托管
dfr service forget  # 移除服务后清理 service marker
```

`dfr` 只是客户端。daemon 没运行时应执行 `dfr start` 或通过服务管理器启动。
`q` / `Ctrl-C` 只退出界面，daemon、代理、订阅和日志继续运行。
`dfr status --json` 在数据面正常时退出 `0`，daemon 不存在为 `2`，代理停止为
`3`，未验证或失败为 `4`。服务托管部署见
[服务模板](#service-templates)。

首次使用先执行 `dfr start`，再执行 `dfr`；在 sing-box 弹窗中安装 sing-box，按
`n` 添加订阅，选择节点后按 `s` 启动。应用代理指向 `http://127.0.0.1:12000` 或
`socks5://127.0.0.1:12000`。

主要键位：`q` 退出，`s` 启动/停止代理，`R` 重启代理（两次确认），`L` 语言选择弹窗，
`?` 帮助，`h`/`l` 或方向键切页，`j`/`k` 或方向键移动/滚动。

## 配置与日志

Linux 与 macOS 遵循 XDG：

```text
$XDG_CONFIG_HOME/dfrelay/config.toml   # 兜底：~/.config/dfrelay/config.toml
$XDG_DATA_HOME/dfrelay/                # 兜底：~/.local/share/dfrelay/
```

数据目录包含受管 sing-box、订阅缓存、运行时配置、inbox 和按天日志（保留 7 天）。
大部分设置可在 TUI 修改；端口、DNS、测试 URL、sing-box 日志级别和 `bypass_lan`
只能编辑 `config.toml`，修改后需重启 daemon（`dfr restart`）。`--config`（`-c`）、
`--data`（`-d`）可覆盖 XDG 路径。

受管 sing-box 可在其弹窗中下载/更新；始终以官方 release digest 校验，上一版保留
用于回滚。

<a id="service-templates"></a>

## 服务模板

建议先用 `dfr start` + `dfr` 完成 sing-box 安装与订阅配置，再启用服务。配置正常时
`dfr serve` 会自动启动代理。下面二选一，不要同时启用。模板会设置
`DFRELAY_SERVICE=1` 与服务身份；服务与 CLI 应使用相同的 `--data` 目录。配置身份
后，daemon 停止时 `dfr start/stop/restart` 会调用服务管理器；daemon 运行中
`dfr start` 只请求启动代理。身份缺失时拒绝并打印手动命令。系统级
systemd/launchd 服务需要 root，DFRelay 不会自动控制；OpenRC 没有用户实例，
`dfr` 以服务同一用户运行（通常是 `sudo dfr ...` 的 root）时自动控制。
DFRelay 本身不会执行 `sudo`。marker 存在时不会回退 ad-hoc：
移除服务后，请先删除 `<data-dir>/service.json`，或在 daemon 停止后执行
`dfr service forget`，再使用 `dfr start`。

### Linux systemd（用户服务）

Unit 文件：`~/.config/systemd/user/dfrelay.service`

```ini
[Unit]
Description=DFRelay proxy manager
After=network.target

[Service]
ExecStart=/usr/local/bin/dfr serve
Environment=DFRELAY_SERVICE=1
Environment=DFRELAY_SERVICE_MANAGER=systemd-user
Environment=DFRELAY_SERVICE_UNIT=dfrelay.service
Restart=on-failure
RestartSec=3
TimeoutStopSec=10
KillMode=mixed
LimitNOFILE=4096

[Install]
WantedBy=default.target
```

```bash
systemctl --user daemon-reload
systemctl --user enable --now dfrelay.service
loginctl enable-linger "$USER"   # 可选：无需交互登录即可启动
systemctl --user restart dfrelay.service
systemctl --user stop dfrelay.service
```

若 `dfr` 不在 `/usr/local/bin`，请调整 `ExecStart`；`DFRELAY_SERVICE_UNIT` 必须与
unit 文件名一致。`dfr stop` 只停止当前服务，不会取消 enable；需要跨登录保持停止时
执行 `systemctl --user disable --now dfrelay.service`。也可用 `User=` 和显式
`HOME` 配置系统级服务；推荐用户服务。

### macOS launchd（LaunchAgent）

文件：`~/Library/LaunchAgents/io.github.fynhq.dfrelay.plist`

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>io.github.fynhq.dfrelay</string>
  <key>ProgramArguments</key>
  <array>
    <string>/usr/local/bin/dfr</string>
    <string>serve</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>DFRELAY_SERVICE</key>
    <string>1</string>
    <key>DFRELAY_SERVICE_MANAGER</key>
    <string>launchd-gui</string>
    <key>DFRELAY_SERVICE_UNIT</key>
    <string>io.github.fynhq.dfrelay</string>
    <key>DFRELAY_SERVICE_TARGET</key>
    <string>/Users/YOUR_USER/Library/LaunchAgents/io.github.fynhq.dfrelay.plist</string>
    <key>HOME</key>
    <string>/Users/YOUR_USER</string>
    <key>PATH</key>
    <string>/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>ThrottleInterval</key>
  <integer>10</integer>
  <key>ExitTimeOut</key>
  <integer>20</integer>
  <key>AbandonProcessGroup</key>
  <false/>
  <key>WorkingDirectory</key>
  <string>/Users/YOUR_USER</string>
</dict>
</plist>
```

```bash
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/io.github.fynhq.dfrelay.plist
launchctl kickstart -k gui/$(id -u)/io.github.fynhq.dfrelay
launchctl bootout gui/$(id -u)/io.github.fynhq.dfrelay
```

替换 `YOUR_USER` 并调整二进制路径与 target。`DFRELAY_SERVICE_UNIT` 必须与 plist
`Label` 一致，`DFRELAY_SERVICE_TARGET` 必须指向该 plist。LaunchAgent 在登录时启动。
`dfr stop` 使用 `launchctl bootout`，plist 仍在，下次登录会重新加载；target 路径用于
停止后再次 bootstrap。系统级 LaunchDaemon（`/Library/LaunchDaemons`）不受
DFRelay 自动控制。

### Linux OpenRC（Alpine 系统服务）

Init 脚本：`/etc/init.d/dfrelay`

```sh
#!/sbin/openrc-run
description="DFRelay proxy manager"

command="/usr/local/bin/dfr"
command_args="serve"
command_background=true
pidfile="/run/${RC_SVCNAME}.pid"

export DFRELAY_SERVICE=1
export DFRELAY_SERVICE_MANAGER=openrc-system
export DFRELAY_SERVICE_UNIT=dfrelay
```

```bash
rc-service dfrelay start
rc-update add dfrelay default
rc-service dfrelay restart
rc-service dfrelay stop
```

若 `dfr` 不在 `/usr/local/bin`，请调整 `command`；`DFRELAY_SERVICE_UNIT` 必须与
init 脚本名一致。OpenRC 没有用户实例，服务默认以 root 运行；脚本可用 `command_user`
指定其他用户。只有 `dfr` 与服务以同一用户运行时（通常是 `sudo dfr ...`）才会直接
调用 `rc-service`，否则打印手动命令。OpenRC 不提供主进程 PID，`dfr` 在停止/重启前
无法交叉校验 PID。

## 安全

- 代理默认只监听回环；局域网访问需显式开启，开启后监听 IPv4 `0.0.0.0`。同时设置
  局域网用户名和密码后启用 HTTP/SOCKS 认证；认证只做访问控制，不加密流量。
- 私有、链路本地、ULA 等目标默认直连。
- 订阅 URL 与节点凭据按密钥处理；配置、缓存、日志使用私有权限。配置解析错误只报告
  类别与位置，不记录源码行。DFRelay 不修改系统 DNS，也不自动设置系统代理。
- daemon 会经本地代理定期请求第三方 IP 回显服务，用于启动时及之后每隔数分钟显示出口
  IP；回显地址可在 `config.toml` 修改，当前不能关闭查询。

## 第三方软件

DFRelay 不内嵌 sing-box。官方二进制单独下载，按 GPL-3.0-or-later 使用并保存在
DFRelay 数据目录；不支持外部自定义路径。

## 许可证

基于 MIT 许可发布，见 [LICENSE](../LICENSE)。
