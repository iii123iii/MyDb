use std::sync::atomic::{AtomicU64, Ordering};

static ACTIVE_CONNECTIONS: AtomicU64 = AtomicU64::new(0);
static TOTAL_CONNECTIONS: AtomicU64 = AtomicU64::new(0);
static QUERIES: AtomicU64 = AtomicU64::new(0);
static QUERY_ERRORS: AtomicU64 = AtomicU64::new(0);
static QUERY_LATENCY_MS: AtomicU64 = AtomicU64::new(0);
static CHECKPOINTS: AtomicU64 = AtomicU64::new(0);
static VACUUMS: AtomicU64 = AtomicU64::new(0);

pub fn init(server_name: &str, bind_addr: &str) {
    eprintln!("event=start server={server_name} bind_addr={bind_addr}");
}

pub fn connection_opened() {
    ACTIVE_CONNECTIONS.fetch_add(1, Ordering::Relaxed);
    TOTAL_CONNECTIONS.fetch_add(1, Ordering::Relaxed);
}

pub fn connection_closed() {
    ACTIVE_CONNECTIONS.fetch_sub(1, Ordering::Relaxed);
}

pub fn query_finished(elapsed_ms: u64, ok: bool) {
    QUERIES.fetch_add(1, Ordering::Relaxed);
    QUERY_LATENCY_MS.fetch_add(elapsed_ms, Ordering::Relaxed);
    if !ok {
        QUERY_ERRORS.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn maintenance_finished(checkpoint_ran: bool, vacuum_ran: bool) {
    if checkpoint_ran {
        CHECKPOINTS.fetch_add(1, Ordering::Relaxed);
    }
    if vacuum_ran {
        VACUUMS.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn health_body() -> &'static str {
    "ok\n"
}

pub fn metrics_body() -> String {
    format!(
        concat!(
            "db_active_connections {}\n",
            "db_total_connections {}\n",
            "db_queries_total {}\n",
            "db_query_errors_total {}\n",
            "db_query_latency_ms_total {}\n",
            "db_checkpoints_total {}\n",
            "db_vacuums_total {}\n",
        ),
        ACTIVE_CONNECTIONS.load(Ordering::Relaxed),
        TOTAL_CONNECTIONS.load(Ordering::Relaxed),
        QUERIES.load(Ordering::Relaxed),
        QUERY_ERRORS.load(Ordering::Relaxed),
        QUERY_LATENCY_MS.load(Ordering::Relaxed),
        CHECKPOINTS.load(Ordering::Relaxed),
        VACUUMS.load(Ordering::Relaxed),
    )
}
