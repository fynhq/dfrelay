# DFRelay

DFRelay is a terminal UI proxy manager for Linux and macOS. It runs the
official [sing-box](https://github.com/SagerNet/sing-box) as an external
process and exposes an HTTP/SOCKS mixed proxy on loopback by default.

**DFRelay is not a VPN and provides no TUN, system proxy, GUI/web UI, or remote
control.**

English | [中文](doc/README.zh.md) | [فارسی](doc/README.fa.md) | [Русский](doc/README.ru.md) | [العربية](doc/README.ar.md) | [Español](doc/README.es.md)

## Features

- Loopback HTTP/SOCKS mixed proxy (`127.0.0.1:12000`, plus `[::1]:12000` when
  available); optional LAN access with HTTP/SOCKS authentication.
- Clash/Mihomo YAML, Base64 URI lists, sing-box JSON, and plain URI
  subscriptions; latency-based selection, keyword filters, manual switching,
  and failed-node recovery.
- Unattended-operation safeguards: a last-known-good node snapshot, startup
  Clash API and mixed-proxy canaries, guarded adoption of suspicious
  subscription shrink, low-frequency restart retries that never stop, and
  `dfr status --json` for external monitoring.
- TUI with live traffic, connection counts, current node, local/proxy IP, logs
  with level and app/sing-box source filters, and a sing-box management popup.
- UI in Chinese, English, Persian, Russian, Arabic, and Spanish; switch with the
  `L` language picker.
- Headless daemon for systemd/launchd/OpenRC, with foreground `dfr serve`; the
  TUI is a client and never owns the daemon lifecycle.
- Low memory footprint: typically about 31 MB resident excluding the TUI
  (`dfr` 3–4 MB, sing-box 26–28 MB); actual usage varies by platform and node
  count.
- sing-box updates stay manual through its info popup; DFRelay itself has no
  in-app update check. Re-run `install.sh` to upgrade `dfr`.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/fynhq/dfrelay/main/install.sh | sh
```

The installer downloads the latest release, verifies it against `SHA256SUMS`,
and installs or upgrades `dfr` in place. It never invokes `sudo`: if the target
directory is not writable, rerun it with `sudo`.

`dfr` is a short name and may collide with another tool; use `dfr --version` or
the full path when in doubt.

## Usage

```bash
dfr                 # attach the TUI; the daemon must already be running
dfr start           # start an ad-hoc daemon, or the configured service
dfr stop            # stop an ad-hoc daemon, or the configured service
dfr restart         # restart an ad-hoc daemon, or the configured service
dfr status          # show daemon mode, proxy state, data-plane health, and node
dfr status --json   # stable machine-readable status for monitoring
dfr serve           # run the daemon in the foreground for systemd/launchd
dfr service forget  # remove the service marker after removing the service
```

`dfr` is a pure client. If the daemon is not running, start it with `dfr start`
or a service manager. `q` / `Ctrl-C` only exit the TUI; the daemon, proxy,
subscriptions, and logs keep running. `dfr status --json` exits `0` for a
healthy data plane, `2` when the daemon is absent, `3` when the proxy is down,
and `4` when it is unverified or failed. For supervisor-managed deployments, see
[Service templates](#service-templates).

On first use, run `dfr start`, then `dfr`; install sing-box from its popup, add
a subscription with `n`, select nodes, and start the proxy with `s`. Point
applications at `http://127.0.0.1:12000` or `socks5://127.0.0.1:12000`.

Main keys: `q` exit, `s` start/stop proxy, `R` restart proxy (twice), `L`
language picker, `?` help, `h`/`l` or arrows switch pages, and `j`/`k` or
arrows move/scroll.

## Configuration and logs

Linux and macOS use XDG paths:

```text
$XDG_CONFIG_HOME/dfrelay/config.toml   # fallback: ~/.config/dfrelay/config.toml
$XDG_DATA_HOME/dfrelay/                # fallback: ~/.local/share/dfrelay/
```

The data directory holds the managed sing-box binary, subscription cache,
runtime configuration, inbox, and daily logs (kept for 7 days). Most settings
are in the TUI; port, DNS, test URL, sing-box log level, and `bypass_lan` are
edited only in `config.toml`, and changes require a daemon restart
(`dfr restart`). `--config` (`-c`) and `--data` (`-d`) override the XDG paths.

The managed sing-box can be downloaded or updated from its popup; the official
release digest is the trust anchor, and the previous binary is kept for
rollback.

<a id="service-templates"></a>

## Service templates

Run `dfr start` + `dfr` once to install sing-box and configure subscriptions
before enabling a service. `dfr serve` starts the proxy automatically when the
configuration is valid. Choose one supervisor below; do not enable both. The
templates set `DFRELAY_SERVICE=1` and the service identity; keep the same
`--data` directory for the service and the CLI. With the identity, `dfr start`,
`dfr stop`, and `dfr restart` invoke the supervisor while the daemon is
stopped; `dfr start` on a running daemon only asks it to start the proxy.
Without the identity they refuse and print the supervisor command. System-level
systemd/launchd services require root and are not controlled automatically;
OpenRC services (there is no user instance) are controlled when `dfr` runs as
the service user, usually root via `sudo dfr ...`. DFRelay never runs `sudo`
itself. A recorded service marker never falls back to ad-hoc: after removing
a service, delete `<data-dir>/service.json` or run `dfr service forget` (daemon
stopped) before using `dfr start` ad hoc.

### Linux systemd (user service)

Unit file: `~/.config/systemd/user/dfrelay.service`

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
loginctl enable-linger "$USER"   # optional: start without an interactive login
systemctl --user restart dfrelay.service
systemctl --user stop dfrelay.service
```

Adjust `ExecStart` if `dfr` is installed outside `/usr/local/bin`; keep
`DFRELAY_SERVICE_UNIT` equal to the unit file name. `dfr stop` stops the
service now but leaves it enabled; to keep it stopped across logins, run
`systemctl --user disable --now dfrelay.service`. A system-wide service can use
`User=` and an explicit `HOME`; a user service is recommended.

### macOS launchd (LaunchAgent)

File: `~/Library/LaunchAgents/io.github.fynhq.dfrelay.plist`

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

Replace `YOUR_USER` and adjust the binary path and target. Keep the label and
path in `DFRELAY_SERVICE_UNIT`/`DFRELAY_SERVICE_TARGET` equal to the plist
`Label` and path. A LaunchAgent starts at login. `dfr stop` uses
`launchctl bootout`; the plist remains and is loaded again at the next login,
and the target path is required to bootstrap the job again after a stop. A
system-wide LaunchDaemon in `/Library/LaunchDaemons` is not controlled by
`dfr`.

### Linux OpenRC (Alpine system service)

Init script: `/etc/init.d/dfrelay`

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

Adjust `command` if `dfr` is installed outside `/usr/local/bin`; keep
`DFRELAY_SERVICE_UNIT` equal to the init script name. OpenRC has no user
instance, so the service runs as root unless the script sets `command_user`.
`dfr start/stop/restart` call `rc-service` directly only when run as the same
user as the daemon (usually `sudo dfr ...`); otherwise they print the
`rc-service` command. OpenRC does not expose the service main PID, so `dfr`
cannot cross-check it before stopping or restarting the service.

## Security

- The proxy binds loopback by default. LAN access is opt-in and binds IPv4
  `0.0.0.0`; when both a LAN username and password are set, the mixed proxy
  requires HTTP/SOCKS authentication. Authentication is access control, not
  traffic encryption.
- Private, link-local, ULA, and local-only targets bypass the proxy by default.
- Subscription URLs and node credentials are treated as secrets; configuration,
  cache, and logs use private permissions. Configuration parse errors report only
  the category and position, never the source line. DFRelay does not change system
  DNS or configure a system proxy.
- The daemon periodically requests a third-party IP echo endpoint through the
  local proxy to display the exit IP on startup, then every few minutes. The
  endpoint is configurable in `config.toml`; the lookup cannot currently be
  disabled.

## Third-party software

DFRelay does not bundle sing-box. The official binary is downloaded separately
under GPL-3.0-or-later and stored in the DFRelay data directory; custom external
sing-box paths are not supported.

## License

Released under the MIT license. See [LICENSE](LICENSE).
