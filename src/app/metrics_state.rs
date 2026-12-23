use super::*;

pub(crate) struct MetricsState {
    pub(crate) nodes: Vec<Node>,
    pub(crate) metrics: MetricsSnapshot,
    pub(crate) node_delays: HashMap<String, u64>,
    pub(crate) delay_testing: HashSet<String>,
    pub(crate) up_speed: f64,
    pub(crate) down_speed: f64,
    pub(crate) last_totals: Option<(u64, u64, Instant)>,
    pub(crate) local_ips: Vec<String>,
    pub(crate) proxy_ips: Vec<String>,
    pub(crate) last_local_ips: Instant,
    pub(crate) last_proxy_ips: Instant,
    pub(crate) proxy_ips_in_flight: bool,
    pub(crate) proxy_ip_backoff_secs: u64,
    pub(crate) proxy_ip_failures: u32,
    pub(crate) delay_sweep_running: bool,
    pub(crate) last_delay_sweep: Option<Instant>,
    pub(crate) last_metrics_restart: Option<Instant>,
    pub(crate) idle_since: Option<Instant>,
    pub(crate) viewer_active: Arc<AtomicBool>,
    pub(crate) connections_wake: Arc<Notify>,
    pub(crate) proxies_wake: Arc<Notify>,
    pub(crate) sample_seq: Arc<AtomicU64>,
    pub(crate) last_connections_seq: u64,
    pub(crate) last_proxies_seq: u64,
}

impl Default for MetricsState {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            metrics: MetricsSnapshot::default(),
            node_delays: HashMap::new(),
            delay_testing: HashSet::new(),
            up_speed: 0.0,
            down_speed: 0.0,
            last_totals: None,
            local_ips: Vec::new(),
            proxy_ips: Vec::new(),
            last_local_ips: Instant::now(),
            last_proxy_ips: Instant::now(),
            proxy_ips_in_flight: false,
            proxy_ip_backoff_secs: 5,
            proxy_ip_failures: 0,
            delay_sweep_running: false,
            last_delay_sweep: None,
            last_metrics_restart: None,
            idle_since: None,
            viewer_active: Arc::new(AtomicBool::new(false)),
            connections_wake: Arc::new(Notify::new()),
            proxies_wake: Arc::new(Notify::new()),
            sample_seq: Arc::new(AtomicU64::new(0)),
            last_connections_seq: 0,
            last_proxies_seq: 0,
        }
    }
}
