use super::{FooterHint, HelpSection};

pub(super) const ES_HELP_FOOTER: &[FooterHint] = &[
    FooterHint {
        key: "L",
        label: "Idioma",
    },
    FooterHint {
        key: "?",
        label: "ayuda",
    },
    FooterHint {
        key: "q",
        label: "salir",
    },
];
pub(super) const ES_HELP_SECTIONS: &[HelpSection] = &[
    HelpSection {
        title: "General",
        lines: &[
            "q / Ctrl-C  salir de la interfaz; el daemon sigue",
            "dfr stop  detener el daemon temporal; con servicio usa systemctl/launchctl",
            "?  ayuda; ? o Esc vuelve",
            "h / l o ←/→  página",
            "s  iniciar/detener proxy",
            "R  reiniciar proxy (dos veces)",
            "r  actualizar página (incluida IP del proxy)",
            "L  selector de idioma",
            "j/k o ↓↑  navegar; g/G o Home/End inicio/fin",
        ],
    },
    HelpSection {
        title: "Resumen",
        lines: &["Enter  ir a Registros si hay error"],
    },
    HelpSection {
        title: "Nodos",
        lines: &[
            "Enter  elegir nodo (se aplica al iniciar)",
            "a  selección automática",
            "n  orden por nombre/defecto",
            "t  probar nodo seleccionado",
            "r  reprobar todos los nodos",
        ],
    },
    HelpSection {
        title: "Suscripciones",
        lines: &["n  añadir", "e / Enter  editar", "d  dos veces para borrar"],
    },
    HelpSection {
        title: "Conexiones",
        lines: &["j/k  explorar conexiones", "Enter  copiar destino"],
    },
    HelpSection {
        title: "Registros",
        lines: &[
            "j/k  desplazar; abajo reanuda el seguimiento",
            "f  seguir registro",
            "d  ciclo de hora (hora/fecha y hora/oculta)",
            "v  ciclo de nivel",
            "x  ciclo de origen (todo/app/sing-box)",
            "c  limpiar vista (los archivos se conservan)",
            "Enter  detalle (j/k, g/G)",
        ],
    },
    HelpSection {
        title: "Ajustes",
        lines: &[
            "j/k  seleccionar",
            "Enter  alternar/editar/copiar/abrir",
            "info de sing-box: estado; Enter abre la ventana",
            "Puerto/DNS/URL de prueba en config.toml; rutas de solo lectura",
            "Auth LAN: define usuario y contraseña",
            "Ventana: Tab/↑↓ campo, ←/→ cursor, ▸ activo",
            "Esc  cerrar ventana",
        ],
    },
    HelpSection {
        title: "Ajustes/sing-box",
        lines: &[
            "d  descargar/actualizar la última",
            "b  cambiar a la anterior (dos veces)",
            "el registro de sing-box es de solo lectura; edita config.toml y reinicia",
            "p  copiar ruta",
            "r  reescanear inbox",
            "Enter  instalar el seleccionado",
            "Esc  atrás",
        ],
    },
];
