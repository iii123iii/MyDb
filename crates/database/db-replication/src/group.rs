use db_common::{DbError, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub term: u64,
    pub index: u64,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct ReplicaNode {
    pub node_id: u64,
    pub healthy: bool,
}

#[derive(Debug, Clone)]
pub struct ReplicaGroup {
    term: u64,
    leader_id: u64,
    replicas: Vec<ReplicaNode>,
    log: Vec<LogEntry>,
    commit_index: u64,
    applied_index: u64,
}

impl ReplicaGroup {
    pub fn new(leader_id: u64, replica_count: u64) -> Self {
        let replicas = (0..replica_count)
            .map(|index| ReplicaNode { node_id: index + 1, healthy: true })
            .collect();
        Self { term: 1, leader_id, replicas, log: Vec::new(), commit_index: 0, applied_index: 0 }
    }

    pub fn append(&mut self, payload: Vec<u8>) -> Result<LogEntry> {
        self.ensure_quorum()?;

        let entry = LogEntry { term: self.term, index: self.log.len() as u64 + 1, payload };
        self.log.push(entry.clone());
        self.commit_index = entry.index;
        self.applied_index = entry.index;
        Ok(entry)
    }

    pub fn append_remote(&mut self, payload: Vec<u8>) -> LogEntry {
        let entry = LogEntry { term: self.term, index: self.log.len() as u64 + 1, payload };
        self.log.push(entry.clone());
        self.applied_index = entry.index;
        entry
    }

    pub fn ensure_quorum(&self) -> Result<()> {
        if self.healthy_replica_count() < self.quorum_size() {
            return Err(DbError::invalid_state("replica quorum unavailable"));
        }
        Ok(())
    }

    pub fn set_health(&mut self, node_id: u64, healthy: bool) {
        if let Some(replica) = self.replicas.iter_mut().find(|replica| replica.node_id == node_id) {
            replica.healthy = healthy;
        }
    }

    pub fn leader_id(&self) -> u64 {
        self.leader_id
    }

    pub fn term(&self) -> u64 {
        self.term
    }

    pub fn commit_index(&self) -> u64 {
        self.commit_index
    }

    pub fn applied_index(&self) -> u64 {
        self.applied_index
    }

    pub fn promote_leader(&mut self, node_id: u64) -> Result<()> {
        if !self.replicas.iter().any(|replica| replica.node_id == node_id && replica.healthy) {
            return Err(DbError::invalid_state("cannot promote unhealthy or unknown replica"));
        }
        self.ensure_quorum()?;
        self.term += 1;
        self.leader_id = node_id;
        Ok(())
    }

    pub fn quorum_size(&self) -> usize {
        (self.replicas.len() / 2) + 1
    }

    pub fn healthy_replica_count(&self) -> usize {
        self.replicas.iter().filter(|replica| replica.healthy).count()
    }

    pub fn replicas(&self) -> &[ReplicaNode] {
        &self.replicas
    }

    pub fn log_len(&self) -> usize {
        self.log.len()
    }
}
