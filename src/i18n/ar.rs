use super::{FooterHint, HelpSection};

pub(super) const AR_HELP_FOOTER: &[FooterHint] = &[
    FooterHint {
        key: "L",
        label: "اللغة",
    },
    FooterHint {
        key: "?",
        label: "مساعدة",
    },
    FooterHint {
        key: "q",
        label: "خروج",
    },
];
pub(super) const AR_HELP_SECTIONS: &[HelpSection] = &[
    HelpSection {
        title: "عام",
        lines: &[
            "q / Ctrl-C  خروج من الواجهة؛ يبقى daemon يعمل",
            "dfr stop  إيقاف daemon المؤقت؛ مستخدمو الخدمة يستخدمون systemctl/launchctl",
            "?  مساعدة؛ ? أو Esc للعودة",
            "h / l أو ←/→  صفحة",
            "s  تشغيل/إيقاف الوكيل",
            "R  إعادة تشغيل الوكيل (مرتين)",
            "r  تحديث الصفحة (مع IP الوكيل)",
            "L  اختيار اللغة",
            "j/k أو ↓↑  تنقل؛ g/G أو Home/End البداية/النهاية",
        ],
    },
    HelpSection {
        title: "الرئيسية",
        lines: &["Enter  الانتقال إلى السجلات عند وجود خطأ"],
    },
    HelpSection {
        title: "العقد",
        lines: &[
            "Enter  اختيار العقدة (يُطبق عند التشغيل)",
            "a  اختيار تلقائي",
            "n  ترتيب الاسم/الافتراضي",
            "t  اختبار العقدة المحددة",
            "r  إعادة اختبار كل العقد",
        ],
    },
    HelpSection {
        title: "الاشتراكات",
        lines: &["n  إضافة", "e / Enter  تعديل", "d  مرتان للحذف"],
    },
    HelpSection {
        title: "الاتصالات",
        lines: &["j/k  تصفح الاتصالات", "Enter  نسخ الوجهة"],
    },
    HelpSection {
        title: "السجلات",
        lines: &[
            "j/k  تمرير؛ الأسفل يستأنف المتابعة",
            "f  متابعة السجل",
            "d  تبديل عرض الوقت (وقت/تاريخ ووقت/مخفي)",
            "v  تبديل المستوى",
            "x  تبديل المصدر (الكل/التطبيق/sing-box)",
            "c  مسح العرض (تبقى الملفات)",
            "Enter  التفاصيل (j/k، g/G)",
        ],
    },
    HelpSection {
        title: "الإعدادات",
        lines: &[
            "j/k  تحديد",
            "Enter  تبديل/تعديل/نسخ/فتح",
            "معلومات sing-box: الحالة؛ Enter يفتح النافذة",
            "المنفذ/DNS/URL الاختبار في config.toml؛ المسارات للقراءة فقط",
            "مصادقة LAN: عيّن الاسم وكلمة المرور معاً",
            "النافذة: Tab/↑↓ حقل، ←/→ مؤشر، ▸ الحقل النشط",
            "Esc  إغلاق النافذة",
        ],
    },
    HelpSection {
        title: "الإعدادات/sing-box",
        lines: &[
            "d  تنزيل/تحديث الأحدث",
            "b  التبديل إلى السابق (مرتين)",
            "سجل sing-box للقراءة فقط؛ عدّل config.toml ثم أعد التشغيل",
            "p  نسخ المسار",
            "r  إعادة فحص inbox",
            "Enter  تثبيت المحدد",
            "Esc  رجوع",
        ],
    },
];
