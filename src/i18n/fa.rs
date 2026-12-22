use super::{FooterHint, HelpSection};

pub(super) const FA_HELP_FOOTER: &[FooterHint] = &[
    FooterHint {
        key: "L",
        label: "زبان",
    },
    FooterHint {
        key: "?",
        label: "راهنما",
    },
    FooterHint {
        key: "q",
        label: "خروج از رابط",
    },
];
pub(super) const FA_HELP_SECTIONS: &[HelpSection] = &[
    HelpSection {
        title: "همگانی",
        lines: &[
            "q / Ctrl-C  خروج از رابط؛ daemon در حال اجرا می ماند",
            "dfr stop  توقف daemon موقت؛ کاربران سرویس از systemctl/launchctl استفاده کنند",
            "?  راهنما؛ ? یا Esc بازمی گردد",
            "h / l یا ←/→  صفحه",
            "s  شروع/توقف پروکسی",
            "R  راه اندازی مجدد پروکسی (دو بار)",
            "r  به روزرسانی صفحه فعلی (شامل IP پروکسی)",
            "L  انتخاب زبان",
            "j/k یا ↓↑  پیمایش؛ g/G یا Home/End ابتدا/انتها",
        ],
    },
    HelpSection {
        title: "نمای کلی",
        lines: &["Enter  هنگام خطا به گزارش ها برو"],
    },
    HelpSection {
        title: "گره ها",
        lines: &[
            "Enter  انتخاب گره (پس از شروع اعمال می شود)",
            "a  انتخاب خودکار",
            "n  مرتب سازی نام/پیش فرض",
            "t  تست گره انتخاب شده",
            "r  تست مجدد همه گره ها",
        ],
    },
    HelpSection {
        title: "اشتراک ها",
        lines: &["n  افزودن", "e / Enter  ویرایش", "d  دو بار برای حذف"],
    },
    HelpSection {
        title: "اتصال ها",
        lines: &["j/k  مرور اتصال ها", "Enter  کپی مقصد"],
    },
    HelpSection {
        title: "گزارش ها",
        lines: &[
            "j/k  پیمایش؛ انتها دنبال کردن را از سر می گیرد",
            "f  کلید دنبال کردن",
            "d  چرخه نمایش زمان (زمان/تاریخ و زمان/پنهان)",
            "v  چرخه سطح",
            "x  چرخه منبع (همه/برنامه/sing-box)",
            "c  پاک کردن نما (فایل ها می مانند)",
            "Enter  جزئیات (j/k، g/G)",
        ],
    },
    HelpSection {
        title: "تنظیمات",
        lines: &[
            "j/k  انتخاب",
            "Enter  تغییر/ویرایش/کپی/باز کردن",
            "اطلاعات sing-box: وضعیت؛ Enter باز کردن پنجره",
            "پورت/DNS/URL تست نیاز به config.toml دارند؛ مسیرها فقط خواندنی",
            "احراز محلی: نام کاربری و رمز هر دو تنظیم شوند",
            "پنجره: Tab/↑↓ فیلد، ←/→ نشانگر، ▸ فیلد فعال",
            "Esc  بستن پنجره",
        ],
    },
    HelpSection {
        title: "تنظیمات/sing-box",
        lines: &[
            "d  دانلود/به روزرسانی آخرین نسخه",
            "b  تغییر به نسخه قبلی (دو بار)",
            "گزارش sing-box فقط خواندنی است؛ config.toml را ویرایش و راه اندازی مجدد کنید",
            "p  کپی مسیر",
            "r  بازخوانی inbox",
            "Enter  نصب مورد انتخاب شده",
            "Esc  بازگشت",
        ],
    },
];
