# DFRelay

DFRelay — менеджер прокси с терминальным интерфейсом (TUI) для Linux и macOS. Он
запускает официальный [sing-box](https://github.com/SagerNet/sing-box) как внешний
процесс и по умолчанию предоставляет смешанный HTTP/SOCKS-прокси на loopback.

**DFRelay не является VPN и не предоставляет TUN, системный прокси, GUI/веб-интерфейс
или удалённое управление.**

[English](../README.md) | [中文](README.zh.md) | [فارسی](README.fa.md) | Русский | [العربية](README.ar.md) | [Español](README.es.md)

## Возможности

- Смешанный HTTP/SOCKS-прокси на loopback (`127.0.0.1:12000`, плюс `[::1]:12000`,
  когда доступен); опциональный доступ из локальной сети с аутентификацией
  HTTP/SOCKS.
- Подписки Clash/Mihomo YAML, списки URI в Base64, sing-box JSON и обычные URI;
  выбор по задержке, фильтры по ключевым словам, ручное переключение и
  восстановление отказавших узлов.
- Защита для работы без присмотра: снимок последнего рабочего состояния узлов
  (LKG), стартовые canary-проверки Clash API и mixed-прокси, осторожное принятие
  подозрительного сокращения подписки, редкие повторные перезапуски, которые
  никогда не прекращаются, и `dfr status --json` для внешнего мониторинга.
- TUI с живым трафиком, числом соединений, текущим узлом, локальным/прокси IP,
  журналами с фильтрами по уровню и источнику app/sing-box, а также окном
  управления sing-box.
- Интерфейс на китайском, английском, персидском, русском, арабском и испанском;
  переключение по клавише `L`.
- Фоновый daemon для systemd/launchd/OpenRC и запуск `dfr serve` на переднем плане;
  TUI — только клиент и никогда не управляет жизненным циклом daemon.
- Низкое потребление памяти: обычно около 31 МБ резидентной памяти без учёта TUI
  (`dfr` 3–4 МБ, sing-box 26–28 МБ); фактическое значение зависит от платформы и
  числа узлов.
- Обновления sing-box остаются ручными через его окно информации; у самого DFRelay
  нет встроенной проверки обновлений. Для обновления `dfr` повторно запустите
  `install.sh`.

## Установка

```bash
curl -fsSL https://raw.githubusercontent.com/fynhq/dfrelay/main/install.sh | sh
```

Установщик загружает последний релиз, проверяет его по `SHA256SUMS` и устанавливает
или обновляет `dfr` на месте. Он никогда не вызывает `sudo`: если каталог назначения
недоступен для записи, запустите скрипт повторно с `sudo`.

`dfr` — короткое имя и может конфликтовать с другим инструментом; при сомнениях
используйте `dfr --version` или полный путь.

## Использование

```bash
dfr                 # подключить TUI; daemon уже должен быть запущен
dfr start           # запустить ad-hoc daemon или настроенную службу
dfr stop            # остановить ad-hoc daemon или настроенную службу
dfr restart         # перезапустить ad-hoc daemon или настроенную службу
dfr status          # показать режим daemon, состояние прокси, data plane и узел
dfr status --json   # стабильный машиночитаемый статус для мониторинга
dfr serve           # запустить daemon на переднем плане для systemd/launchd
dfr service forget  # удалить service marker после удаления службы
```

`dfr` — чистый клиент. Если daemon не запущен, запустите его командой `dfr start`
или через менеджер служб. `q` / `Ctrl-C` закрывают только TUI; daemon, прокси,
подписки и журналы продолжают работать. `dfr status --json` завершается с кодом `0`
при здоровом data plane, `2` при отсутствии daemon, `3` при остановленном прокси и
`4` при непроверенном или неуспешном состоянии. Для развёртываний под управлением
супервизора см. [Шаблоны служб](#service-templates).

При первом использовании выполните `dfr start`, затем `dfr`; установите sing-box из
его окна, добавьте подписку клавишей `n`, выберите узлы и запустите прокси клавишей
`s`. Направьте приложения на `http://127.0.0.1:12000` или
`socks5://127.0.0.1:12000`.

Основные клавиши: `q` — выход, `s` — пуск/остановка прокси, `R` — перезапуск прокси
(дважды), `L` — выбор языка, `?` — справка, `h`/`l` или стрелки — переключение
страниц, `j`/`k` или стрелки — перемещение/прокрутка.

## Конфигурация и журналы

Linux и macOS используют пути XDG:

```text
$XDG_CONFIG_HOME/dfrelay/config.toml   # fallback: ~/.config/dfrelay/config.toml
$XDG_DATA_HOME/dfrelay/                # fallback: ~/.local/share/dfrelay/
```

Каталог данных содержит управляемый бинарник sing-box, кэш подписок, конфигурацию
времени выполнения, inbox и ежедневные журналы (хранятся 7 дней). Большинство
настроек доступны в TUI; порт, DNS, тестовый URL, уровень журналов sing-box и
`bypass_lan` редактируются только в `config.toml`, а изменения требуют перезапуска
daemon (`dfr restart`). `--config` (`-c`) и `--data` (`-d`) переопределяют пути XDG.

Управляемый sing-box можно загрузить или обновить из его окна; digest официального
релиза служит якорем доверия, а предыдущий бинарник сохраняется для отката.

<a id="service-templates"></a>

## Шаблоны служб

Один раз выполните `dfr start` + `dfr`, чтобы установить sing-box и настроить
подписки, прежде чем включать службу. `dfr serve` автоматически запускает прокси при
корректной конфигурации. Выберите один супервизор ниже; не включайте оба. Шаблоны
задают `DFRELAY_SERVICE=1` и идентичность службы; каталог `--data` у службы и CLI
должен совпадать. С идентичностью команды `dfr start`, `dfr stop` и `dfr restart`
вызывают супервизор, пока daemon остановлен; `dfr start` при работающем daemon лишь
просит его запустить прокси. Без идентичности они отказываются и печатают команду
супервизора. Системные службы systemd/launchd требуют root и не управляются
автоматически; службы OpenRC (у которых нет пользовательского экземпляра)
управляются, когда `dfr` запущен от того же пользователя, что и служба, обычно root
через `sudo dfr ...`. Сам DFRelay никогда не запускает `sudo`. Записанный service
marker никогда не откатывается к ad-hoc: после удаления службы удалите
`<data-dir>/service.json` или выполните `dfr service forget` (при остановленном
daemon), прежде чем использовать `dfr start` в режиме ad-hoc.

### Linux systemd (пользовательская служба)

Файл unit: `~/.config/systemd/user/dfrelay.service`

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

Скорректируйте `ExecStart`, если `dfr` установлен вне `/usr/local/bin`;
`DFRELAY_SERVICE_UNIT` должен совпадать с именем файла unit. `dfr stop` немедленно
останавливает службу, но оставляет её включённой; чтобы она оставалась остановленной
между входами, выполните `systemctl --user disable --now dfrelay.service`.
Общесистемная служба может использовать `User=` и явный `HOME`; рекомендуется
пользовательская служба.

### macOS launchd (LaunchAgent)

Файл: `~/Library/LaunchAgents/io.github.fynhq.dfrelay.plist`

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

Замените `YOUR_USER` и скорректируйте путь к бинарнику и target. `Label` в plist
должен совпадать с `DFRELAY_SERVICE_UNIT`, а путь plist — с
`DFRELAY_SERVICE_TARGET`. LaunchAgent запускается при входе. `dfr stop` использует
`launchctl bootout`; plist остаётся и загружается снова при следующем входе, а путь
target нужен для повторного bootstrap после остановки. Общесистемный LaunchDaemon в
`/Library/LaunchDaemons` не управляется `dfr`.

### Linux OpenRC (системная служба Alpine)

Init-скрипт: `/etc/init.d/dfrelay`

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

Скорректируйте `command`, если `dfr` установлен вне `/usr/local/bin`;
`DFRELAY_SERVICE_UNIT` должен совпадать с именем init-скрипта. У OpenRC нет
пользовательского экземпляра, поэтому служба работает от root, если скрипт не задаёт
`command_user`. `dfr start/stop/restart` вызывают `rc-service` напрямую только при
запуске от того же пользователя, что и daemon (обычно `sudo dfr ...`); иначе они
печатают команду `rc-service`. OpenRC не предоставляет главный PID службы, поэтому
`dfr` не может сверить его перед остановкой или перезапуском службы.

## Безопасность

- Прокси по умолчанию слушает loopback. Доступ из локальной сети включается явно и
  привязывается к IPv4 `0.0.0.0`; когда заданы и имя пользователя, и пароль для LAN,
  mixed-прокси требует аутентификацию HTTP/SOCKS. Аутентификация — это контроль
  доступа, а не шифрование трафика.
- Частные, link-local, ULA и локальные адреса по умолчанию идут мимо прокси.
- URL подписок и учётные данные узлов считаются секретами; конфигурация, кэш и
  журналы используют приватные права. Ошибки разбора конфигурации сообщают только
  категорию и позицию, никогда исходную строку. DFRelay не меняет системный DNS и не
  настраивает системный прокси.
- daemon периодически запрашивает сторонний сервис эха IP через локальный прокси,
  чтобы показывать исходящий IP при запуске и затем каждые несколько минут. Адрес
  сервиса настраивается в `config.toml`; сейчас этот запрос нельзя отключить.

## Стороннее ПО

DFRelay не включает в себя sing-box. Официальный бинарник загружается отдельно под
GPL-3.0-or-later и хранится в каталоге данных DFRelay; внешние пользовательские пути
к sing-box не поддерживаются.

## Лицензия

Распространяется по лицензии MIT. См. [LICENSE](../LICENSE).
