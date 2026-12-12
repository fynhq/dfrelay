# DFRelay

DFRelay هو مدير وكيل (proxy) بواجهة طرفية (TUI) لنظامي Linux وmacOS. يشغّل
[sing-box](https://github.com/SagerNet/sing-box) الرسمي كعملية خارجية ويوفّر
افتراضياً وكيلاً مختلطاً HTTP/SOCKS على loopback.

**DFRelay ليس VPN ولا يوفّر TUN أو وكيلاً نظامياً أو واجهة رسومية/ويب أو تحكماً عن
بُعد.**

[English](../README.md) | [中文](README.zh.md) | [فارسی](README.fa.md) | [Русский](README.ru.md) | العربية | [Español](README.es.md)

## الميزات

- وكيل مختلط HTTP/SOCKS على loopback (`127.0.0.1:12000`، وإضافة `[::1]:12000` عند
  توفّره)؛ وصول اختياري إلى الشبكة المحلية مع مصادقة HTTP/SOCKS.
- اشتراكات Clash/Mihomo YAML وقوائم URI بترميز Base64 وsing-box JSON وURI عادية؛
  اختيار تلقائي حسب زمن الاستجابة، ومرشّحات كلمات مفتاحية، وتبديل يدوي، واستعادة
  العقد الفاشلة.
- حمايات التشغيل بلا إشراف: لقطة لأحدث حالة سليمة للعقد (LKG)، وفحوص canary عند
  البدء لواجهة Clash API والوكيل المختلط، وقبول حذر للانخفاض المشبوه في الاشتراك،
  وإعادة محاولات إعادة تشغيل منخفضة التكرار لا تتوقف أبداً، و`dfr status --json`
  للمراقبة الخارجية.
- واجهة TUI تعرض حركة المرور الحيّة وعدد الاتصالات والعقدة الحالية وعنوان IP
  المحلي/عبر الوكيل، وسجلات مع مرشّحات المستوى والمصدر app/sing-box، ونافذة إدارة
  sing-box.
- الواجهة باللغات الصينية والإنجليزية والفارسية والروسية والعربية والإسبانية؛
  والتبديل عبر المفتاح `L`.
- daemon بلا واجهة لـ systemd/launchd/OpenRC، مع `dfr serve` في المقدمة؛ وواجهة TUI
  مجرّد عميل ولا تملك دورة حياة daemon أبداً.
- استهلاك منخفض للذاكرة: عادةً نحو 31 ميغابايت مقيمة دون احتساب TUI (`dfr` من 3 إلى
  4 ميغابايت، وsing-box من 26 إلى 28 ميغابايت)؛ ويختلف الاستهلاك الفعلي حسب المنصة
  وعدد العقد.
- تبقى تحديثات sing-box يدوية من نافذة معلوماته؛ ولا يملك DFRelay نفسه فحص تحديث
  داخل التطبيق. أعد تشغيل `install.sh` لترقية `dfr`.

## التثبيت

```bash
curl -fsSL https://raw.githubusercontent.com/fynhq/dfrelay/main/install.sh | sh
```

يقوم المثبّت بتنزيل أحدث إصدار والتحقق منه عبر `SHA256SUMS` وتثبيت `dfr` أو ترقيته
في مكانه. لا يستدعي `sudo` أبداً: إذا تعذّرت الكتابة في المجلد الهدف، فأعد تشغيل
السكربت باستخدام `sudo`.

`dfr` اسم قصير وقد يتعارض مع أداة أخرى؛ استخدم `dfr --version` أو المسار الكامل عند
الشك.

## الاستخدام

```bash
dfr                 # الاتصال بواجهة TUI؛ يجب أن يكون daemon قيد التشغيل بالفعل
dfr start           # تشغيل daemon مؤقت أو الخدمة المُهيّأة
dfr stop            # إيقاف daemon المؤقت أو الخدمة المُهيّأة
dfr restart         # إعادة تشغيل daemon المؤقت أو الخدمة المُهيّأة
dfr status          # عرض نمط daemon وحالة الوكيل وصحة data plane والعقدة
dfr status --json   # حالة مستقرة قابلة للقراءة آلياً للمراقبة
dfr serve           # تشغيل daemon في المقدمة من أجل systemd/launchd
dfr service forget  # حذف service marker بعد إزالة الخدمة
```

`dfr` عميل خالص. إذا لم يكن daemon قيد التشغيل فشغّله بواسطة `dfr start` أو مدير
خدمات. `q` / `Ctrl-C` يخرجان من واجهة TUI فقط؛ ويستمر daemon والوكيل والاشتراكات
والسجلات في العمل. يُرجع `dfr status --json` الرمز `0` عندما يكون data plane سليماً،
و`2` عند غياب daemon، و`3` عند توقف الوكيل، و`4` عند كونه غير متحقَّق أو فاشلاً.
عمليات النشر الخاضعة لمدير خدمات موضّحة في [قوالب الخدمة](#service-templates).

عند أول استخدام نفّذ `dfr start` ثم `dfr`؛ ثبّت sing-box من نافذته، وأضف اشتراكاً
بالمفتاح `n`، واختر العقد ثم شغّل الوكيل بالمفتاح `s`. وجّه التطبيقات إلى
`http://127.0.0.1:12000` أو `socks5://127.0.0.1:12000`.

المفاتيح الرئيسية: `q` خروج، `s` تشغيل/إيقاف الوكيل، `R` إعادة تشغيل الوكيل
(مرتين)، `L` اختيار اللغة، `?` مساعدة، `h`/`l` أو الأسهم لتبديل الصفحات، و`j`/`k`
أو الأسهم للتنقل/التمرير.

## الإعدادات والسجلات

يستخدم Linux وmacOS مسارات XDG:

```text
$XDG_CONFIG_HOME/dfrelay/config.toml   # fallback: ~/.config/dfrelay/config.toml
$XDG_DATA_HOME/dfrelay/                # fallback: ~/.local/share/dfrelay/
```

يحتوي مجلد البيانات على ثنائي sing-box المُدار، وذاكرة الاشتراكات المؤقتة، وإعدادات
وقت التشغيل، وصندوق الوارد inbox، والسجلات اليومية (تُحفظ 7 أيام). معظم الإعدادات
متاحة في واجهة TUI؛ أما المنفذ وDNS وعنوان الاختبار ومستوى سجلات sing-box وخيار
`bypass_lan` فتُحرَّر فقط في `config.toml`، وتتطلب التغييرات إعادة تشغيل daemon
(`dfr restart`). يسمح `--config` (`-c`) و`--data` (`-d`) بتجاوز مسارات XDG.

يمكن تنزيل sing-box المُدار أو تحديثه من نافذته؛ إذ يُعدّ digest الإصدار الرسمي مرجع
الثقة، ويُحتفظ بالثنائي السابق للرجوع إليه.

<a id="service-templates"></a>

## قوالب الخدمة

نفّذ `dfr start` + `dfr` مرة واحدة لتثبيت sing-box وتهيئة الاشتراكات قبل تفعيل أي
خدمة. يشغّل `dfr serve` الوكيل تلقائياً عندما تكون الإعدادات صالحة. اختر مشرفاً
واحداً من التالي؛ لا تفعّل الاثنين معاً. تضبط القوالب `DFRELAY_SERVICE=1` وهوية
الخدمة؛ ويجب أن يستخدم كل من الخدمة وCLI المجلد `--data` نفسه. مع وجود الهوية،
تستدعي `dfr start` و`dfr stop` و`dfr restart` المشرف عندما يكون daemon متوقفاً؛
ويطلب `dfr start` من daemon العامل بدء الوكيل فقط. وبدون الهوية ترفض هذه الأوامر
وتطبع أمر المشرف. تتطلب خدمات systemd/launchd على مستوى النظام صلاحيات root ولا
تُدار تلقائياً؛ أما خدمات OpenRC (التي ليس لها نسخة مستخدم) فتُدار عندما يعمل `dfr`
بالمستخدم نفسه الذي تعمل به الخدمة، وعادةً root عبر `sudo dfr ...`. ولا يشغّل
DFRelay نفسه `sudo` أبداً. لا يعود service marker المسجّل إلى النمط ad-hoc أبداً:
بعد إزالة خدمة احذف `<data-dir>/service.json` أو نفّذ `dfr service forget` (مع إيقاف
daemon) قبل استخدام `dfr start` بشكل ad-hoc.

### Linux systemd (خدمة المستخدم)

ملف unit: `~/.config/systemd/user/dfrelay.service`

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

عدّل `ExecStart` إذا ثُبّت `dfr` خارج `/usr/local/bin`؛ ويجب أن يساوي
`DFRELAY_SERVICE_UNIT` اسم ملف unit. يوقف `dfr stop` الخدمة الآن لكنه يبقيها
مفعّلة؛ ولإبقائها متوقفة بين عمليات تسجيل الدخول نفّذ
`systemctl --user disable --now dfrelay.service`. يمكن لخدمة على مستوى النظام
استخدام `User=` و`HOME` صريح؛ ويُوصى بخدمة المستخدم.

### macOS launchd (LaunchAgent)

الملف: `~/Library/LaunchAgents/io.github.fynhq.dfrelay.plist`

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

استبدل `YOUR_USER` وعدّل مسار الثنائي وtarget. يجب أن يطابق `Label` في plist قيمة
`DFRELAY_SERVICE_UNIT`، وأن يشير `DFRELAY_SERVICE_TARGET` إلى مسار plist نفسه.
يبدأ LaunchAgent عند تسجيل الدخول. يستخدم `dfr stop` الأمر `launchctl bootout`؛
ويبقى plist ويُحمَّل مجدداً عند تسجيل الدخول التالي، ويلزم مسار target لإعادة
bootstrap بعد الإيقاف. لا يتحكم `dfr` في LaunchDaemon على مستوى النظام في
`/Library/LaunchDaemons`.

### Linux OpenRC (خدمة نظام Alpine)

سكربت init: `/etc/init.d/dfrelay`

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

عدّل `command` إذا ثُبّت `dfr` خارج `/usr/local/bin`؛ ويجب أن يساوي
`DFRELAY_SERVICE_UNIT` اسم سكربت init. ليس لدى OpenRC نسخة مستخدم، لذا تعمل الخدمة
بصلاحيات root ما لم يضبط السكربت `command_user`. لا تستدعي
`dfr start/stop/restart` الأمر `rc-service` مباشرةً إلا عند التشغيل بالمستخدم نفسه
الذي يعمل به daemon (عادةً `sudo dfr ...`)؛ وإلا فإنها تطبع أمر `rc-service`. لا
يكشف OpenRC معرف العملية الرئيسية للخدمة، لذا لا يستطيع `dfr` التحقق المتقاطع منه
قبل إيقاف الخدمة أو إعادة تشغيلها.

## الأمان

- يرتبط الوكيل افتراضياً بـ loopback فقط. الوصول من الشبكة المحلية اختياري ويُنصت
  على IPv4 `0.0.0.0`؛ وعند ضبط اسم مستخدم وكلمة مرور للشبكة المحلية معاً يتطلب
  الوكيل المختلط مصادقة HTTP/SOCKS. المصادقة تحكّم في الوصول وليست تشفيراً لحركة
  المرور.
- الوجهات الخاصة وlink-local وULA والمحلية فقط تتجاوز الوكيل افتراضياً.
- تُعامل عناوين الاشتراك وبيانات اعتماد العقد كأسرار؛ وتستخدم الإعدادات والذاكرة
  المؤقتة والسجلات أذونات خاصة. تُبلغ أخطاء تحليل الإعدادات عن الفئة والموضع فقط،
  ولا تسجّل السطر المصدر أبداً. لا يغيّر DFRelay نظام DNS ولا يضبط وكيلاً نظامياً.
- يطلب daemon دورياً عبر الوكيل المحلي خدمة خارجية لعكس IP بهدف عرض عنوان IP
  الخارجي عند البدء ثم كل بضع دقائق. عنوان الخدمة قابل للتهيئة في `config.toml`؛
  ولا يمكن حالياً تعطيل هذا الاستعلام.

## برامج خارجية

لا يضمّن DFRelay برنامج sing-box. يُنزَّل الثنائي الرسمي منفصلاً بموجب
GPL-3.0-or-later ويُخزَّن في مجلد بيانات DFRelay؛ ولا تُدعم المسارات الخارجية
المخصّصة لـ sing-box.

## الترخيص

يُصدر بموجب ترخيص MIT. راجع [LICENSE](../LICENSE).
