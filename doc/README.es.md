# DFRelay

DFRelay es un gestor de proxy con interfaz de terminal (TUI) para Linux y macOS.
Ejecuta el [sing-box](https://github.com/SagerNet/sing-box) oficial como proceso
externo y expone por defecto un proxy mixto HTTP/SOCKS en loopback.

**DFRelay no es una VPN y no ofrece TUN, proxy del sistema, interfaz gráfica/web ni
control remoto.**

[English](../README.md) | [中文](README.zh.md) | [فارسی](README.fa.md) | [Русский](README.ru.md) | [العربية](README.ar.md) | Español

## Características

- Proxy mixto HTTP/SOCKS en loopback (`127.0.0.1:12000`, más `[::1]:12000` cuando
  está disponible); acceso opcional a la LAN con autenticación HTTP/SOCKS.
- Suscripciones Clash/Mihomo YAML, listas de URI en Base64, sing-box JSON y URI
  simples; selección por latencia, filtros de palabras clave, cambio manual y
  recuperación de nodos fallidos.
- Protecciones para operación desatendida: una instantánea del último estado
  bueno conocido (LKG), canaries de arranque para Clash API y el proxy mixto,
  adopción prudente de reducciones sospechosas de la suscripción, reintentos de
  reinicio de baja frecuencia que nunca se detienen y `dfr status --json` para
  monitorización externa.
- TUI con tráfico en vivo, número de conexiones, nodo actual, IP local/del proxy,
  registros con filtros de nivel y origen app/sing-box, y una ventana de gestión
  de sing-box.
- Interfaz en chino, inglés, persa, ruso, árabe y español; cambia con el selector
  de idioma `L`.
- Daemon sin interfaz para systemd/launchd/OpenRC, con `dfr serve` en primer
  plano; la TUI es un cliente y nunca controla el ciclo de vida del daemon.
- Bajo consumo de memoria: normalmente unos 31 MB residentes sin contar la TUI
  (`dfr` 3–4 MB, sing-box 26–28 MB); el uso real varía según la plataforma y el
  número de nodos.
- Las actualizaciones de sing-box siguen siendo manuales desde su ventana de
  información; DFRelay no tiene comprobación de actualizaciones dentro de la
  aplicación. Vuelve a ejecutar `install.sh` para actualizar `dfr`.

## Instalación

```bash
curl -fsSL https://raw.githubusercontent.com/fynhq/dfrelay/main/install.sh | sh
```

El instalador descarga la última versión, la verifica con `SHA256SUMS` e instala
o actualiza `dfr` en su sitio. Nunca invoca `sudo`: si el directorio de destino
no es escribible, vuelve a ejecutarlo con `sudo`.

`dfr` es un nombre corto y puede coincidir con otra herramienta; en caso de duda
usa `dfr --version` o la ruta completa.

## Uso

```bash
dfr                 # conecta la TUI; el daemon ya debe estar en ejecución
dfr start           # inicia un daemon ad-hoc o el servicio configurado
dfr stop            # detiene un daemon ad-hoc o el servicio configurado
dfr restart         # reinicia un daemon ad-hoc o el servicio configurado
dfr status          # muestra el modo del daemon, el estado del proxy, data plane y el nodo
dfr status --json   # estado estable y legible por máquina para monitorización
dfr serve           # ejecuta el daemon en primer plano para systemd/launchd
dfr service forget  # elimina el service marker tras quitar el servicio
```

`dfr` es un cliente puro. Si el daemon no está en ejecución, inícialo con
`dfr start` o con un gestor de servicios. `q` / `Ctrl-C` solo salen de la TUI; el
daemon, el proxy, las suscripciones y los registros siguen funcionando.
`dfr status --json` sale con `0` cuando el data plane está sano, `2` cuando no
hay daemon, `3` cuando el proxy está caído y `4` cuando no está verificado o ha
fallado. Para despliegues gestionados por un supervisor, consulta
[Plantillas de servicio](#service-templates).

En el primer uso ejecuta `dfr start` y luego `dfr`; instala sing-box desde su
ventana, añade una suscripción con `n`, selecciona nodos e inicia el proxy con
`s`. Apunta las aplicaciones a `http://127.0.0.1:12000` o
`socks5://127.0.0.1:12000`.

Teclas principales: `q` salir, `s` iniciar/detener el proxy, `R` reiniciar el
proxy (dos veces), `L` selector de idioma, `?` ayuda, `h`/`l` o flechas para
cambiar de página, y `j`/`k` o flechas para moverse/desplazarse.

## Configuración y registros

Linux y macOS usan rutas XDG:

```text
$XDG_CONFIG_HOME/dfrelay/config.toml   # fallback: ~/.config/dfrelay/config.toml
$XDG_DATA_HOME/dfrelay/                # fallback: ~/.local/share/dfrelay/
```

El directorio de datos contiene el binario gestionado de sing-box, la caché de
suscripciones, la configuración en tiempo de ejecución, el inbox y los registros
diarios (se conservan 7 días). La mayoría de los ajustes están en la TUI; el
puerto, DNS, la URL de prueba, el nivel de registro de sing-box y `bypass_lan`
solo se editan en `config.toml`, y los cambios requieren reiniciar el daemon
(`dfr restart`). `--config` (`-c`) y `--data` (`-d`) sustituyen las rutas XDG.

El sing-box gestionado se puede descargar o actualizar desde su ventana; el
digest de la versión oficial es el ancla de confianza y el binario anterior se
conserva para revertir.

<a id="service-templates"></a>

## Plantillas de servicio

Ejecuta una vez `dfr start` + `dfr` para instalar sing-box y configurar las
suscripciones antes de habilitar un servicio. `dfr serve` inicia el proxy
automáticamente cuando la configuración es válida. Elige un solo supervisor de
los siguientes; no habilites ambos. Las plantillas definen `DFRELAY_SERVICE=1` y
la identidad del servicio; mantén el mismo directorio `--data` para el servicio
y la CLI. Con la identidad, `dfr start`, `dfr stop` y `dfr restart` invocan al
supervisor mientras el daemon está detenido; `dfr start` con el daemon en
ejecución solo le pide iniciar el proxy. Sin la identidad se niegan y muestran el
comando del supervisor. Los servicios systemd/launchd de nivel de sistema
requieren root y no se controlan automáticamente; los servicios OpenRC (que no
tienen instancia de usuario) se controlan cuando `dfr` se ejecuta como el mismo
usuario que el servicio, normalmente root mediante `sudo dfr ...`. DFRelay nunca
ejecuta `sudo` por sí mismo. Un service marker registrado nunca vuelve a ad-hoc:
tras quitar un servicio, elimina `<data-dir>/service.json` o ejecuta
`dfr service forget` (con el daemon detenido) antes de usar `dfr start` de forma
ad-hoc.

### Linux systemd (servicio de usuario)

Archivo unit: `~/.config/systemd/user/dfrelay.service`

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

Ajusta `ExecStart` si `dfr` está instalado fuera de `/usr/local/bin`; mantén
`DFRELAY_SERVICE_UNIT` igual al nombre del archivo unit. `dfr stop` detiene el
servicio ahora pero lo deja habilitado; para mantenerlo detenido entre inicios
de sesión, ejecuta `systemctl --user disable --now dfrelay.service`. Un servicio
de nivel de sistema puede usar `User=` y un `HOME` explícito; se recomienda un
servicio de usuario.

### macOS launchd (LaunchAgent)

Archivo: `~/Library/LaunchAgents/io.github.fynhq.dfrelay.plist`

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

Sustituye `YOUR_USER` y ajusta la ruta del binario y el target. Mantén la
`Label` del plist y la ruta en `DFRELAY_SERVICE_UNIT`/`DFRELAY_SERVICE_TARGET`
iguales al `Label` y a la ruta del plist. Un LaunchAgent arranca al iniciar
sesión. `dfr stop` usa `launchctl bootout`; el plist permanece y se vuelve a
cargar en el siguiente inicio de sesión, y la ruta target es necesaria para
volver a hacer bootstrap tras una parada. Un LaunchDaemon de nivel de sistema en
`/Library/LaunchDaemons` no lo controla `dfr`.

### Linux OpenRC (servicio de sistema Alpine)

Script init: `/etc/init.d/dfrelay`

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

Ajusta `command` si `dfr` está instalado fuera de `/usr/local/bin`; mantén
`DFRELAY_SERVICE_UNIT` igual al nombre del script init. OpenRC no tiene
instancia de usuario, así que el servicio se ejecuta como root salvo que el
script defina `command_user`. `dfr start/stop/restart` llaman a `rc-service`
directamente solo cuando se ejecutan como el mismo usuario que el daemon
(normalmente `sudo dfr ...`); de lo contrario imprimen el comando `rc-service`.
OpenRC no expone el PID principal del servicio, por lo que `dfr` no puede
verificarlo antes de detener o reiniciar el servicio.

## Seguridad

- El proxy escucha solo en loopback por defecto. El acceso a la LAN es opcional
  y enlaza IPv4 `0.0.0.0`; cuando se definen a la vez usuario y contraseña de
  LAN, el proxy mixto exige autenticación HTTP/SOCKS. La autenticación es
  control de acceso, no cifrado del tráfico.
- Los destinos privados, link-local, ULA y solo locales evitan el proxy por
  defecto.
- Las URL de suscripción y las credenciales de los nodos se tratan como
  secretos; la configuración, la caché y los registros usan permisos privados.
  Los errores de análisis de configuración solo informan la categoría y la
  posición, nunca la línea de origen. DFRelay no cambia el DNS del sistema ni
  configura un proxy del sistema.
- El daemon solicita periódicamente, a través del proxy local, un servicio
  externo de eco de IP para mostrar la IP de salida al arrancar y luego cada
  pocos minutos. El endpoint se configura en `config.toml`; actualmente la
  consulta no se puede desactivar.

## Software de terceros

DFRelay no incluye sing-box. El binario oficial se descarga por separado bajo
GPL-3.0-or-later y se guarda en el directorio de datos de DFRelay; no se admiten
rutas externas personalizadas de sing-box.

## Licencia

Publicado bajo la licencia MIT. Consulta [LICENSE](../LICENSE).
