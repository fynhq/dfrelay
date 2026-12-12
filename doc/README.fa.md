# DFRelay

DFRelay یک مدیر پروکسی با رابط کاربری متنی (TUI) برای لینوکس و macOS است. این
برنامهٔ رسمی [sing-box](https://github.com/SagerNet/sing-box) را به‌عنوان یک فرایند
خارجی اجرا می‌کند و به‌صورت پیش‌فرض یک پروکسی ترکیبی HTTP/SOCKS روی loopback ارائه
می‌دهد.

**DFRelay یک VPN نیست و TUN، پروکسی سیستمی، رابط گرافیکی/وب یا کنترل از راه دور
ارائه نمی‌دهد.**

[English](../README.md) | [中文](README.zh.md) | فارسی | [Русский](README.ru.md) | [العربية](README.ar.md) | [Español](README.es.md)

## ویژگی‌ها

- پروکسی ترکیبی HTTP/SOCKS روی loopback (`127.0.0.1:12000` و در صورت امکان
  `[::1]:12000`)؛ دسترسی اختیاری به شبکه محلی همراه با احراز هویت HTTP/SOCKS.
- پشتیبانی از اشتراک‌های Clash/Mihomo YAML، فهرست URI به‌صورت Base64، sing-box JSON
  و URI ساده؛ انتخاب خودکار بر اساس تأخیر، فیلتر کلیدواژه، تغییر دستی و بازیابی
  گره‌های ناموفق.
- محافظت برای اجرای بدون نظارت: عکس فوری از آخرین گرهٔ سالم (LKG)، آزمون‌های canary
  هنگام شروع برای Clash API و پروکسی mixed، پذیرش احتیاطی کاهش مشکوک اشتراک، تلاش‌های
  کم‌تکرار راه‌اندازی مجدد که هرگز متوقف نمی‌شوند، و `dfr status --json` برای پایش
  خارجی.
- TUI با نمایش زندهٔ ترافیک، تعداد اتصال‌ها، گرهٔ فعلی، IP محلی/پروکسی، گزارش‌ها با
  فیلتر سطح و منبع app/sing-box، و پنجرهٔ مدیریت sing-box.
- رابط کاربری به زبان‌های چینی، انگلیسی، فارسی، روسی، عربی و اسپانیایی؛ تغییر زبان با
  کلید `L`.
- daemon بدون رابط گرافیکی برای systemd/launchd/OpenRC، همراه با `dfr serve` در
  پیش‌زمینه؛ TUI فقط یک کلاینت است و هرگز چرخهٔ عمر daemon را در اختیار ندارد.
- مصرف کم حافظه: معمولاً حدود ۳۱ مگابایت اقامت به‌جز TUI (`dfr` ۳–۴ مگابایت،
  sing-box ۲۶–۲۸ مگابایت)؛ مقدار واقعی به پلتفرم و تعداد گره‌ها بستگی دارد.
- به‌روزرسانی sing-box همچنان به‌صورت دستی از پنجرهٔ اطلاعات انجام می‌شود؛ خود DFRelay
  بررسی به‌روزرسانی درون‌برنامه‌ای ندارد. برای ارتقای `dfr` دوباره `install.sh` را
  اجرا کنید.

## نصب

```bash
curl -fsSL https://raw.githubusercontent.com/fynhq/dfrelay/main/install.sh | sh
```

نصب‌کننده آخرین نسخه را دانلود می‌کند، آن را با `SHA256SUMS` بررسی می‌کند و `dfr`
را به‌صورت درجا نصب یا ارتقا می‌دهد. هرگز `sudo` را فراخوانی نمی‌کند: اگر پوشهٔ مقصد
قابل نوشتن نباشد، اسکریپت را با `sudo` دوباره اجرا کنید.

`dfr` نام کوتاهی است و ممکن است با ابزار دیگری تداخل داشته باشد؛ در صورت تردید از
`dfr --version` یا مسیر کامل استفاده کنید.

## استفاده

```bash
dfr                 # اتصال به TUI؛ daemon باید از قبل در حال اجرا باشد
dfr start           # راه‌اندازی یک daemon موقت یا سرویس پیکربندی‌شده
dfr stop            # توقف daemon موقت یا سرویس پیکربندی‌شده
dfr restart         # راه‌اندازی مجدد daemon موقت یا سرویس پیکربندی‌شده
dfr status          # نمایش حالت daemon، وضعیت پروکسی، سلامت data plane و گره
dfr status --json   # وضعیت پایدار و ماشین‌خوان برای پایش
dfr serve           # اجرای daemon در پیش‌زمینه برای systemd/launchd
dfr service forget  # حذف service marker پس از حذف سرویس
```

`dfr` فقط یک کلاینت است. اگر daemon در حال اجرا نیست، آن را با `dfr start` یا یک مدیر
سرویس راه‌اندازی کنید. `q` / `Ctrl-C` فقط TUI را می‌بندند؛ daemon، پروکسی، اشتراک‌ها
و گزارش‌ها به کار خود ادامه می‌دهند. `dfr status --json` برای data plane سالم با `0`،
نبودِ daemon با `2`، توقف پروکسی با `3` و وضعیت تأییدنشده یا ناموفق با `4` خارج
می‌شود. برای استقرار تحت نظر مدیر سرویس، [قالب‌های سرویس](#service-templates) را
ببینید.

در اولین استفاده، ابتدا `dfr start` و سپس `dfr` را اجرا کنید؛ sing-box را از پنجرهٔ آن
نصب کنید، با `n` یک اشتراک اضافه کنید، گره را انتخاب کنید و با `s` پروکسی را اجرا
کنید. برنامه‌ها را به `http://127.0.0.1:12000` یا `socks5://127.0.0.1:12000` اشاره
دهید.

کلیدهای اصلی: `q` خروج، `s` اجرا/توقف پروکسی، `R` راه‌اندازی مجدد پروکسی (دو بار)،
`L` انتخاب زبان، `?` راهنما، `h`/`l` یا کلیدهای جهت‌دار برای تغییر صفحه، و `j`/`k`
یا کلیدهای جهت‌دار برای جابه‌جایی/پیمایش.

## پیکربندی و گزارش‌ها

لینوکس و macOS از مسیرهای XDG استفاده می‌کنند:

```text
$XDG_CONFIG_HOME/dfrelay/config.toml   # fallback: ~/.config/dfrelay/config.toml
$XDG_DATA_HOME/dfrelay/                # fallback: ~/.local/share/dfrelay/
```

پوشهٔ داده شامل باینری مدیریت‌شدهٔ sing-box، حافظهٔ اشتراک‌ها، پیکربندی زمان اجرا،
inbox و گزارش‌های روزانه (۷ روز نگهداری) است. بیشتر تنظیمات در TUI هستند؛ پورت، DNS،
آدرس آزمون، سطح گزارش sing-box و `bypass_lan` فقط در `config.toml` ویرایش می‌شوند و
تغییرات نیازمند راه‌اندازی مجدد daemon (`dfr restart`) هستند. `--config` (`-c`) و
`--data` (`-d`) مسیرهای XDG را جایگزین می‌کنند.

sing-box مدیریت‌شده را می‌توان از پنجرهٔ آن دانلود یا به‌روزرسانی کرد؛ digest نسخهٔ
رسمی مرجع اعتماد است و باینری قبلی برای بازگردانی نگه داشته می‌شود.

<a id="service-templates"></a>

## قالب‌های سرویس

یک‌بار `dfr start` + `dfr` را اجرا کنید تا sing-box نصب و اشتراک‌ها پیکربندی شوند،
سپس سرویس را فعال کنید. وقتی پیکربندی معتبر باشد، `dfr serve` پروکسی را به‌صورت خودکار
راه‌اندازی می‌کند. یکی از مدیرهای زیر را انتخاب کنید؛ هر دو را فعال نکنید. قالب‌ها
`DFRELAY_SERVICE=1` و هویت سرویس را تنظیم می‌کنند؛ پوشهٔ `--data` سرویس و CLI باید
یکسان باشد. با وجود هویت، وقتی daemon متوقف است `dfr start`، `dfr stop` و
`dfr restart` مدیر سرویس را فراخوانی می‌کنند؛ `dfr start` روی daemon در حال اجرا فقط
درخواست اجرای پروکسی می‌دهد. بدون هویت، این دستورها رد می‌شوند و فرمان مدیر سرویس را
چاپ می‌کنند. سرویس‌های سیستمی systemd/launchd به root نیاز دارند و به‌صورت خودکار
کنترل نمی‌شوند؛ سرویس‌های OpenRC (که نمونهٔ کاربری ندارند) وقتی `dfr` با همان کاربر
سرویس اجرا شود کنترل می‌شوند، معمولاً root از طریق `sudo dfr ...`. خود DFRelay هرگز
`sudo` اجرا نمی‌کند. service marker ثبت‌شده هرگز به حالت ad-hoc برنمی‌گردد: پس از حذف
سرویس، پیش از استفادهٔ ad-hoc از `dfr start`، فایل `<data-dir>/service.json` را حذف
کنید یا (با daemon متوقف) `dfr service forget` را اجرا کنید.

### لینوکس systemd (سرویس کاربر)

فایل unit: `~/.config/systemd/user/dfrelay.service`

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

اگر `dfr` خارج از `/usr/local/bin` نصب شده است، `ExecStart` را تنظیم کنید؛
`DFRELAY_SERVICE_UNIT` باید با نام فایل unit یکسان باشد. `dfr stop` سرویس را الان
متوقف می‌کند اما آن را فعال نگه می‌دارد؛ برای توقف پایدار میان ورودها،
`systemctl --user disable --now dfrelay.service` را اجرا کنید. سرویس سراسری سیستم
می‌تواند از `User=` و `HOME` صریح استفاده کند؛ سرویس کاربر توصیه می‌شود.

### macOS launchd (LaunchAgent)

فایل: `~/Library/LaunchAgents/io.github.fynhq.dfrelay.plist`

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

`YOUR_USER` را جایگزین کنید و مسیر باینری و target را تنظیم کنید. `Label` در plist
باید با `DFRELAY_SERVICE_UNIT` و مسیر plist با `DFRELAY_SERVICE_TARGET` یکسان باشد.
LaunchAgent هنگام ورود شروع به کار می‌کند. `dfr stop` از `launchctl bootout` استفاده
می‌کند؛ plist باقی می‌ماند و در ورود بعدی دوباره بارگذاری می‌شود، و مسیر target برای
bootstrap دوباره پس از توقف لازم است. LaunchDaemon سراسری در
`/Library/LaunchDaemons` توسط `dfr` کنترل نمی‌شود.

### لینوکس OpenRC (سرویس سیستمی Alpine)

اسکریپت init: `/etc/init.d/dfrelay`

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

اگر `dfr` خارج از `/usr/local/bin` نصب شده است، `command` را تنظیم کنید؛
`DFRELAY_SERVICE_UNIT` باید با نام اسکریپت init یکسان باشد. OpenRC نمونهٔ کاربری ندارد،
بنابراین سرویس به‌صورت root اجرا می‌شود مگر اینکه اسکریپت `command_user` را تنظیم کند.
`dfr start/stop/restart` فقط زمانی مستقیماً `rc-service` را فراخوانی می‌کنند که با همان
کاربر daemon اجرا شوند (معمولاً `sudo dfr ...`)؛ در غیر این صورت فرمان `rc-service`
را چاپ می‌کنند. OpenRC شناسهٔ فرایند اصلی سرویس را ارائه نمی‌دهد، بنابراین `dfr` پیش
از توقف یا راه‌اندازی مجدد نمی‌تواند آن را بررسی متقابل کند.

## امنیت

- پروکسی به‌صورت پیش‌فرض فقط به loopback متصل می‌شود. دسترسی به شبکه محلی اختیاری است
  و IPv4 `0.0.0.0` را متصل می‌کند؛ وقتی نام کاربری و گذرواژهٔ LAN هر دو تنظیم شوند،
  پروکسی mixed احراز هویت HTTP/SOCKS را الزامی می‌کند. احراز هویت فقط کنترل دسترسی
  است، نه رمزنگاری ترافیک.
- مقصدهای خصوصی، link-local، ULA و فقط-محلی به‌صورت پیش‌فرض از پروکسی عبور نمی‌کنند.
- نشانی‌های اشتراک و اعتبارنامه‌های گره به‌عنوان راز نگهداری می‌شوند؛ پیکربندی،
  حافظهٔ نهان و گزارش‌ها از مجوزهای خصوصی استفاده می‌کنند. خطاهای تجزیهٔ پیکربندی فقط
  دسته و موقعیت را گزارش می‌کنند و هرگز خود خط را نشان نمی‌دهند. DFRelay سیستم DNS را
  تغییر نمی‌دهد و پروکسی سیستمی را تنظیم نمی‌کند.
- daemon به‌صورت دوره‌ای از طریق پروکسی محلی به یک سرویس بازتاب IP شخص ثالث درخواست
  می‌فرستد تا IP خروجی را هنگام شروع و سپس هر چند دقیقه نمایش دهد. آدرس این سرویس در
  `config.toml` قابل تنظیم است؛ فعلاً نمی‌توان این پرس‌وجو را غیرفعال کرد.

## نرم‌افزارهای شخص ثالث

DFRelay شامل sing-box نیست. باینری رسمی به‌صورت جداگانه تحت GPL-3.0-or-later دانلود
می‌شود و در پوشهٔ دادهٔ DFRelay نگهداری می‌شود؛ مسیرهای سفارشی خارجی برای sing-box
پشتیبانی نمی‌شوند.

## مجوز

تحت مجوز MIT منتشر می‌شود. [LICENSE](../LICENSE) را ببینید.
