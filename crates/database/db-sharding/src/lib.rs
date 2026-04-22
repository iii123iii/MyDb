use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use db_common::{DbError, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardAssignment {
    pub shard_id: u32,
    pub node_id: u64,
}

#[derive(Debug, Clone)]
pub struct ShardMap {
    shard_count: u32,
    nodes: Vec<u64>,
}

impl ShardMap {
    pub fn new(shard_count: u32, nodes: Vec<u64>) -> Self {
        Self::try_new(shard_count, nodes).expect("shard map requires shards and nodes")
    }

    pub fn try_new(shard_count: u32, nodes: Vec<u64>) -> Result<Self> {
        if shard_count == 0 {
            return Err(DbError::invalid_input("shard map requires at least one shard"));
        }
        if nodes.is_empty() {
            return Err(DbError::invalid_input("shard map requires at least one node"));
        }
        Ok(Self { shard_count, nodes })
    }

    pub fn assign<T: Hash>(&self, key: &T) -> ShardAssignment {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        let shard_id = (hasher.finish() as u32) % self.shard_count;
        let node_id = self.nodes[shard_id as usize % self.nodes.len()];
        ShardAssignment { shard_id, node_id }
    }

    pub fn shard_count(&self) -> u32 {
        self.shard_count
    }

    pub fn nodes(&self) -> &[u64] {
        &self.nodes
    }
}

#[cfg(test)]
mod tests {
    use super::ShardMap;

    #[test]
    fn assigns_keys_to_known_nodes() {
        let map = ShardMap::new(8, vec![1, 2, 3]);
        let assignment = map.assign(&"users:1");
        assert!(assignment.node_id >= 1 && assignment.node_id <= 3);
    }

    #[test]
    fn rejects_empty_topology() {
        assert!(ShardMap::try_new(0, vec![1]).is_err());
        assert!(ShardMap::try_new(4, Vec::new()).is_err());
    }
}
