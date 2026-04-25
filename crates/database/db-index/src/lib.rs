use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ops::Bound;
use std::sync::{Arc, RwLock};

use db_common::{DbError, Result};
use db_types::Value;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IndexKey {
    Parameter(usize),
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
            Value::Parameter(v) => Self::Parameter(*v),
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

impl Ord for IndexKey {
    fn cmp(&self, other: &Self) -> Ordering {
        use IndexKey::*;
        let rank = |key: &IndexKey| match key {
            Null => 0,
            Parameter(_) => 1,
            SmallInt(_) => 2,
            Integer(_) => 3,
            BigInt(_) => 4,
            Real(_) => 5,
            Double(_) => 6,
            Numeric(_) => 7,
            Boolean(_) => 8,
            Text(_) => 9,
            Date(_) => 10,
            Timestamp(_) => 11,
            Binary(_) => 12,
            Json(_) => 13,
            Uuid(_) => 14,
        };
        match rank(self).cmp(&rank(other)) {
            Ordering::Equal => match (self, other) {
                (Null, Null) => Ordering::Equal,
                (Parameter(left), Parameter(right)) => left.cmp(right),
                (SmallInt(left), SmallInt(right)) => left.cmp(right),
                (Integer(left), Integer(right)) => left.cmp(right),
                (BigInt(left), BigInt(right)) => left.cmp(right),
                (Real(left), Real(right)) => left.cmp(right),
                (Double(left), Double(right)) => left.cmp(right),
                (Numeric(left), Numeric(right)) => left.cmp(right),
                (Boolean(left), Boolean(right)) => left.cmp(right),
                (Text(left), Text(right)) => left.cmp(right),
                (Date(left), Date(right)) => left.cmp(right),
                (Timestamp(left), Timestamp(right)) => left.cmp(right),
                (Binary(left), Binary(right)) => left.cmp(right),
                (Json(left), Json(right)) => left.cmp(right),
                (Uuid(left), Uuid(right)) => left.cmp(right),
                _ => Ordering::Equal,
            },
            ordering => ordering,
        }
    }
}

impl PartialOrd for IndexKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexRangeBound {
    pub key: IndexKey,
    pub inclusive: bool,
}

#[derive(Debug, Clone, Default)]
pub struct BTreeIndex {
    entries: Arc<RwLock<BTreeMap<IndexKey, Vec<u64>>>>,
}

impl BTreeIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&self, key: &Value, row_id: u64) -> Result<()> {
        let mut guard =
            self.entries.write().map_err(|_| DbError::invalid_state("index lock poisoned"))?;
        let row_ids = guard.entry(IndexKey::from(key)).or_default();
        match row_ids.binary_search(&row_id) {
            Ok(_) => {}
            Err(index) => row_ids.insert(index, row_id),
        }
        Ok(())
    }

    pub fn remove(&self, key: &Value, row_id: u64) -> Result<()> {
        let mut guard =
            self.entries.write().map_err(|_| DbError::invalid_state("index lock poisoned"))?;
        let key = IndexKey::from(key);
        let should_remove_key = if let Some(row_ids) = guard.get_mut(&key) {
            if let Ok(index) = row_ids.binary_search(&row_id) {
                row_ids.remove(index);
            }
            row_ids.is_empty()
        } else {
            false
        };
        if should_remove_key {
            guard.remove(&key);
        }
        Ok(())
    }

    pub fn lookup_eq(&self, key: &Value) -> Result<Vec<u64>> {
        if matches!(key, Value::Null) {
            return Ok(Vec::new());
        }
        let guard =
            self.entries.read().map_err(|_| DbError::invalid_state("index lock poisoned"))?;
        Ok(guard.get(&IndexKey::from(key)).cloned().unwrap_or_default())
    }

    pub fn lookup_range(
        &self,
        lower: Option<IndexRangeBound>,
        upper: Option<IndexRangeBound>,
    ) -> Result<Vec<u64>> {
        let guard =
            self.entries.read().map_err(|_| DbError::invalid_state("index lock poisoned"))?;
        let lower = match lower.as_ref() {
            Some(bound) if bound.inclusive => Bound::Included(&bound.key),
            Some(bound) => Bound::Excluded(&bound.key),
            None => Bound::Unbounded,
        };
        let upper = match upper.as_ref() {
            Some(bound) if bound.inclusive => Bound::Included(&bound.key),
            Some(bound) => Bound::Excluded(&bound.key),
            None => Bound::Unbounded,
        };
        Ok(guard.range((lower, upper)).flat_map(|(_, row_ids)| row_ids.iter().copied()).collect())
    }

    pub fn rebuild<I>(&self, rows: I) -> Result<()>
    where
        I: IntoIterator<Item = (Value, u64)>,
    {
        let mut guard =
            self.entries.write().map_err(|_| DbError::invalid_state("index lock poisoned"))?;
        guard.clear();
        for (value, row_id) in rows {
            let row_ids = guard.entry(IndexKey::from(&value)).or_default();
            match row_ids.binary_search(&row_id) {
                Ok(_) => {}
                Err(index) => row_ids.insert(index, row_id),
            }
        }
        Ok(())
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
    use super::{BTreeIndex, IndexKey, IndexRangeBound};
    use db_types::Value;

    #[test]
    fn inserts_and_looks_up_rows() {
        let index = BTreeIndex::new();
        index.insert(&Value::Integer(7), 1).expect("insert first");
        index.insert(&Value::Integer(7), 2).expect("insert second");
        assert_eq!(index.lookup_eq(&Value::Integer(7)).expect("lookup"), vec![1, 2]);
    }

    #[test]
    fn range_lookup_sorts_null_first_but_null_equality_is_empty() {
        let index = BTreeIndex::new();
        index.insert(&Value::Null, 1).expect("insert null");
        index.insert(&Value::Integer(2), 2).expect("insert two");
        index.insert(&Value::Integer(5), 3).expect("insert five");

        assert!(IndexKey::Null < IndexKey::Integer(1));
        assert!(index.lookup_eq(&Value::Null).expect("null eq").is_empty());
        assert_eq!(
            index
                .lookup_range(
                    Some(IndexRangeBound { key: IndexKey::Integer(2), inclusive: true }),
                    Some(IndexRangeBound { key: IndexKey::Integer(5), inclusive: false }),
                )
                .expect("range"),
            vec![2]
        );
    }
}
