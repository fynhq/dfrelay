use super::{FooterHint, HelpSection};

pub(super) const ZH_HELP_FOOTER: &[FooterHint] = &[
    FooterHint {
        key: "L",
        label: "语言",
    },
    FooterHint {
        key: "?",
        label: "帮助",
    },
    FooterHint {
        key: "q",
        label: "退出界面",
    },
];
pub(super) const ZH_HELP_SECTIONS: &[HelpSection] = &[
    HelpSection {
        title: "全局",
        lines: &[
            "q / Ctrl-C  退出界面，后台继续运行",
            "dfr stop  停止 ad-hoc daemon；服务用户用 systemctl/launchctl",
            "?  帮助；再按 ? 或 Esc 返回",
            "h / l 或 ←/→  切页",
            "s  启动/停止代理",
            "R  重启代理（两次确认）",
            "r  刷新当前页（含代理 IP）",
            "L  打开语言选择",
            "j/k 或 ↓↑  导航/滚动；g/G 或 Home/End 首尾",
        ],
    },
    HelpSection {
        title: "总览",
        lines: &["Enter  有错误时跳日志"],
    },
    HelpSection {
        title: "节点",
        lines: &[
            "Enter  选择节点（停止时启动后生效）",
            "a  自动选路",
            "n  名称/默认排序",
            "t  测试选中节点",
            "r  重测全部节点",
        ],
    },
    HelpSection {
        title: "订阅",
        lines: &["n  新增", "e / Enter  编辑", "d  两次删除"],
    },
    HelpSection {
        title: "连接",
        lines: &["j/k  浏览连接", "Enter  复制目标"],
    },
    HelpSection {
        title: "日志",
        lines: &[
            "j/k  滚动；到底自动跟随",
            "f  跟随开关",
            "d  切换时间显示（时间/日期时间/隐藏）",
            "v  循环级别",
            "x  切换来源（全部/app/sing-box）",
            "c  清空视图（不删文件）",
            "Enter  查看详情（j/k、g/G 滚动）",
        ],
    },
    HelpSection {
        title: "设置",
        lines: &[
            "j/k  选择",
            "Enter  切换/编辑/复制/打开",
            "sing-box 信息：状态；Enter 打开弹窗",
            "端口/DNS/测试 URL 需改 config.toml；路径只读",
            "局域网认证：用户名和密码同时设置才启用",
            "弹窗：Tab/↑↓ 切字段，←/→ 光标，▸ 当前字段",
            "Esc  关闭弹窗",
        ],
    },
    HelpSection {
        title: "设置/sing-box",
        lines: &[
            "d  下载/更新最新版",
            "b  切换上一版（两次确认）",
            "sing-box 日志只读；改 config.toml 后重启",
            "p  复制路径",
            "r  重扫 inbox",
            "Enter  安装选中文件",
            "Esc  返回",
        ],
    },
];
