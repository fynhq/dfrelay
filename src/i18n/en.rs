use super::{FooterHint, HelpSection};

pub(super) const EN_HELP_FOOTER: &[FooterHint] = &[
    FooterHint {
        key: "L",
        label: "Language",
    },
    FooterHint {
        key: "?",
        label: "help",
    },
    FooterHint {
        key: "q",
        label: "exit TUI",
    },
];
pub(super) const EN_HELP_SECTIONS: &[HelpSection] = &[
    HelpSection {
        title: "Global",
        lines: &[
            "q / Ctrl-C  exit TUI; daemon keeps running",
            "dfr stop  stop ad-hoc daemon; service users use systemctl/launchctl",
            "?  help; ? or Esc returns",
            "h / l or ←/→  page",
            "s  start/stop proxy",
            "R  restart proxy (twice)",
            "r  refresh page (incl. proxy IP)",
            "L  language picker",
            "j/k or ↓↑  navigate/scroll; g/G or Home/End top/bottom",
        ],
    },
    HelpSection {
        title: "Dashboard",
        lines: &["Enter  jump to Logs on error"],
    },
    HelpSection {
        title: "Nodes",
        lines: &[
            "Enter  select node (applies on start)",
            "a  auto selection",
            "n  name/default sort",
            "t  test selected node",
            "r  retest all nodes",
        ],
    },
    HelpSection {
        title: "Subscriptions",
        lines: &["n  add", "e / Enter  edit", "d  twice to delete"],
    },
    HelpSection {
        title: "Connections",
        lines: &["j/k  browse connections", "Enter  copy target"],
    },
    HelpSection {
        title: "Logs",
        lines: &[
            "j/k  scroll; bottom resumes follow",
            "f  follow tail",
            "d  cycle time display (time/datetime/hidden)",
            "v  cycle level",
            "x  cycle source (all/app/sing-box)",
            "c  clear view (files kept)",
            "Enter  detail (j/k, g/G)",
        ],
    },
    HelpSection {
        title: "Settings",
        lines: &[
            "j/k  select",
            "Enter  toggle/edit/copy/open",
            "sing-box info: status; Enter opens the popup",
            "Port/DNS/Test URL need config.toml; paths read-only",
            "LAN auth: set both username and password",
            "Popup: Tab/↑↓ field, ←/→ cursor, ▸ active",
            "Esc  close popup",
        ],
    },
    HelpSection {
        title: "Settings/sing-box",
        lines: &[
            "d  download/update latest",
            "b  switch previous (twice)",
            "sing-box log is read-only; edit config.toml and restart",
            "p  copy path",
            "r  rescan inbox",
            "Enter  install selected",
            "Esc  back",
        ],
    },
];
