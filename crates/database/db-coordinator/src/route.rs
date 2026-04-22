use db_sharding::ShardAssignment;

pub(crate) const DEFAULT_SHARD_COUNT: u32 = 8;
pub(crate) const DEFAULT_REPLICA_COUNT: u64 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionRoute {
    pub table: Option<String>,
    pub target: Option<ShardAssignment>,
    pub replication: Option<ReplicationRoute>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicationRoute {
    pub leader_id: u64,
    pub healthy_replicas: usize,
    pub quorum_size: usize,
    pub replica_count: usize,
}
