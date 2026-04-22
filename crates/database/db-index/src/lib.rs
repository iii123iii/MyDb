use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use db_common::{DbError, Result};
use db_types::Value;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IndexKey {
    Null,
    SmallInt(i16),
    Integer(i32),
    BigInt(i64),
    Real(u32),
    Double(u64),
    Numeric(String),
    Boolean(bool),
    Text(String),
    Date(String),
    Timestamp(String),
    Binary(Vec<u8>),
    Json(String),
    Uuid(String),
}

impl From<&Value> for IndexKey {
    fn from(value: &Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::SmallInt(v) => Self::SmallInt(*v),
            Value::Integer(v) => Self::Integer(*v),
            Value::BigInt(v) => Self::BigInt(*v),
            Value::Real(v) => Self::Real(v.to_bits()),
            Value::Double(v) => Self::Double(v.to_bits()),
            Value::Numeric(v) => Self::Numeric(v.clone()),
            Value::Boolean(v) => Self::Boolean(*v),
            Value::Text(v) => Self::Text(v.clone()),
            Value::Date(v) => Self::Date(v.clone()),
            Value::Timestamp(v) => Self::Timestamp(v.clone()),
            Value::Binary(v) => Self::Binary(v.clone()),
            Value::Json(v) => Self::Json(v.clone()),
            Value::Uuid(v) => Self::Uuid(v.clone()),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct HashIndex {
    entries: Arc<RwLock<HashMap<IndexKey, Vec<u64>>>>,
}

impl HashIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&self, key: &Value, row_id: u64) -> Result<()> {
        let mut guard =
            self.entries.write().map_err(|_| DbError::invalid_state("index lock poisoned"))?;
        guard.entry(IndexKey::from(key)).or_default().push(row_id);
        Ok(())
    }

    pub fn lookup(&self, key: &Value) -> Result<Vec<u64>> {
        let guard =
            self.entries.read().map_err(|_| DbError::invalid_state("index lock poisoned"))?;
        Ok(guard.get(&IndexKey::from(key)).cloned().unwrap_or_default())
    }

    pub fn clear(&self) -> Result<()> {
        let mut guard =
            self.entries.write().map_err(|_| DbError::invalid_state("index lock poisoned"))?;
        guard.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::HashIndex;
    use db_types::Value;

    #[test]
    fn inserts_and_looks_up_rows() {
        let index = HashIndex::new();
        index.insert(&Value::Integer(7), 1).expect("insert first");
        index.insert(&Value::Integer(7), 2).expect("insert second");
        assert_eq!(index.lookup(&Value::Integer(7)).expect("lookup"), vec![1, 2]);
    }
}
