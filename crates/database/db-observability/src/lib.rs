use std::sync::atomic::{AtomicU64, Ordering};

static ACTIVE_CONNECTIONS: AtomicU64 = AtomicU64::new(0);
static TOTAL_CONNECTIONS: AtomicU64 = AtomicU64::new(0);
static QUERIES: AtomicU64 = AtomicU64::new(0);
static QUERY_ERRORS: AtomicU64 = AtomicU64::new(0);
static QUERY_LATENCY_MS: AtomicU64 = AtomicU64::new(0);
static CHECKPOINTS: AtomicU64 = AtomicU64::new(0);
static VACUUMS: AtomicU64 = AtomicU64::new(0);
static WAL_BYTES: AtomicU64 = AtomicU64::new(0);
static WAL_OVERSIZE_EVENTS: AtomicU64 = AtomicU64::new(0);
static CHECKPOINT_LATENCY_MS: AtomicU64 = AtomicU64::new(0);
static VACUUM_LATENCY_MS: AtomicU64 = AtomicU64::new(0);
static RECOVERY_LATENCY_MS: AtomicU64 = AtomicU64::new(0);
static INDEX_LOAD_LATENCY_MS: AtomicU64 = AtomicU64::new(0);
static INDEX_REBUILD_LATENCY_MS: AtomicU64 = AtomicU64::new(0);
static INDEX_RECOVERY_ERRORS: AtomicU64 = AtomicU64::new(0);
static INDEX_CHECKPOINTS: AtomicU64 = AtomicU64::new(0);
static INDEX_CHECKPOINT_BYTES: AtomicU64 = AtomicU64::new(0);
static BACKUPS_TOTAL: AtomicU64 = AtomicU64::new(0);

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

pub fn storage_observed(wal_bytes: u64, wal_oversized: bool) {
    WAL_BYTES.store(wal_bytes, Ordering::Relaxed);
    if wal_oversized {
        WAL_OVERSIZE_EVENTS.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn checkpoint_observed(elapsed_ms: u64) {
    CHECKPOINT_LATENCY_MS.fetch_add(elapsed_ms, Ordering::Relaxed);
}

pub fn vacuum_observed(elapsed_ms: u64) {
    VACUUM_LATENCY_MS.fetch_add(elapsed_ms, Ordering::Relaxed);
}

pub fn recovery_observed(elapsed_ms: u64) {
    RECOVERY_LATENCY_MS.fetch_add(elapsed_ms, Ordering::Relaxed);
}

pub fn index_rebuild_observed(elapsed_ms: u64) {
    INDEX_REBUILD_LATENCY_MS.fetch_add(elapsed_ms, Ordering::Relaxed);
}

pub fn index_load_observed(elapsed_ms: u64) {
    INDEX_LOAD_LATENCY_MS.fetch_add(elapsed_ms, Ordering::Relaxed);
}

pub fn index_recovery_error_observed(count: u64) {
    INDEX_RECOVERY_ERRORS.fetch_add(count, Ordering::Relaxed);
}

pub fn index_checkpoint_observed(bytes: u64) {
    INDEX_CHECKPOINTS.fetch_add(1, Ordering::Relaxed);
    INDEX_CHECKPOINT_BYTES.fetch_add(bytes, Ordering::Relaxed);
}

pub fn backup_finished() {
    BACKUPS_TOTAL.fetch_add(1, Ordering::Relaxed);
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
            "db_wal_bytes {}\n",
            "db_wal_oversize_events_total {}\n",
            "db_checkpoint_latency_ms_total {}\n",
            "db_vacuum_latency_ms_total {}\n",
            "db_recovery_latency_ms_total {}\n",
            "db_index_load_latency_ms_total {}\n",
            "db_index_rebuild_latency_ms_total {}\n",
            "db_index_recovery_errors_total {}\n",
            "db_index_checkpoints_total {}\n",
            "db_index_checkpoint_bytes_total {}\n",
            "db_backups_total {}\n",
        ),
        ACTIVE_CONNECTIONS.load(Ordering::Relaxed),
        TOTAL_CONNECTIONS.load(Ordering::Relaxed),
        QUERIES.load(Ordering::Relaxed),
        QUERY_ERRORS.load(Ordering::Relaxed),
        QUERY_LATENCY_MS.load(Ordering::Relaxed),
        CHECKPOINTS.load(Ordering::Relaxed),
        VACUUMS.load(Ordering::Relaxed),
        WAL_BYTES.load(Ordering::Relaxed),
        WAL_OVERSIZE_EVENTS.load(Ordering::Relaxed),
        CHECKPOINT_LATENCY_MS.load(Ordering::Relaxed),
        VACUUM_LATENCY_MS.load(Ordering::Relaxed),
        RECOVERY_LATENCY_MS.load(Ordering::Relaxed),
        INDEX_LOAD_LATENCY_MS.load(Ordering::Relaxed),
        INDEX_REBUILD_LATENCY_MS.load(Ordering::Relaxed),
        INDEX_RECOVERY_ERRORS.load(Ordering::Relaxed),
        INDEX_CHECKPOINTS.load(Ordering::Relaxed),
        INDEX_CHECKPOINT_BYTES.load(Ordering::Relaxed),
        BACKUPS_TOTAL.load(Ordering::Relaxed),
    )
}
