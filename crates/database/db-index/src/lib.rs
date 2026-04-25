use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::ops::Bound;
use std::path::Path;
use std::sync::{Arc, RwLock};

use db_common::{DbError, Result, simple_checksum};
use db_types::Value;

pub const INDEX_SNAPSHOT_FORMAT_VERSION: u32 = 1;
const SNAPSHOT_MAGIC: &[u8; 8] = b"DBIDX001";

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

    pub fn save_snapshot(&self, path: &Path) -> Result<IndexSnapshotStats> {
        let guard =
            self.entries.read().map_err(|_| DbError::invalid_state("index lock poisoned"))?;
        let payload = encode_entries(&guard)?;
        let checksum = simple_checksum(&payload);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(SNAPSHOT_MAGIC);
        bytes.extend_from_slice(&INDEX_SNAPSHOT_FORMAT_VERSION.to_be_bytes());
        bytes.extend_from_slice(
            &u64::try_from(payload.len())
                .map_err(|_| DbError::invalid_input("index snapshot payload too large"))?
                .to_be_bytes(),
        );
        bytes.extend_from_slice(&checksum.to_be_bytes());
        bytes.extend_from_slice(&payload);

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_path = path.with_extension("idx.tmp");
        {
            let mut file =
                OpenOptions::new().create(true).write(true).truncate(true).open(&tmp_path)?;
            file.write_all(&bytes)?;
            file.flush()?;
            file.sync_data()?;
        }
        fs::rename(&tmp_path, path)?;
        if let Some(parent) = path.parent()
            && let Ok(dir) = OpenOptions::new().read(true).open(parent)
        {
            let _ = dir.sync_data();
        }
        Ok(IndexSnapshotStats {
            keys: guard.len(),
            row_ids: guard.values().map(Vec::len).sum(),
            bytes: bytes.len() as u64,
        })
    }

    pub fn load_from_snapshot(path: &Path) -> Result<(Self, IndexSnapshotStats)> {
        let mut file = OpenOptions::new().read(true).open(path)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let (entries, stats) = decode_snapshot(&bytes)?;
        let index = Self::new();
        index.replace_entries(entries)?;
        Ok((index, stats))
    }

    fn replace_entries(&self, entries: BTreeMap<IndexKey, Vec<u64>>) -> Result<()> {
        let mut guard =
            self.entries.write().map_err(|_| DbError::invalid_state("index lock poisoned"))?;
        *guard = entries;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IndexSnapshotStats {
    pub keys: usize,
    pub row_ids: usize,
    pub bytes: u64,
}

fn encode_entries(entries: &BTreeMap<IndexKey, Vec<u64>>) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    write_u64(&mut out, entries.len() as u64);
    for (key, row_ids) in entries {
        encode_key(&mut out, key)?;
        write_u64(&mut out, row_ids.len() as u64);
        for row_id in row_ids {
            write_u64(&mut out, *row_id);
        }
    }
    Ok(out)
}

fn decode_snapshot(bytes: &[u8]) -> Result<(BTreeMap<IndexKey, Vec<u64>>, IndexSnapshotStats)> {
    if bytes.len() < SNAPSHOT_MAGIC.len() + 4 + 8 + 4 {
        return Err(DbError::protocol("index snapshot is too short"));
    }
    let mut cursor = 0;
    if &bytes[..SNAPSHOT_MAGIC.len()] != SNAPSHOT_MAGIC {
        return Err(DbError::protocol("index snapshot magic mismatch"));
    }
    cursor += SNAPSHOT_MAGIC.len();
    let version = read_u32(bytes, &mut cursor)?;
    if version != INDEX_SNAPSHOT_FORMAT_VERSION {
        return Err(DbError::protocol(format!(
            "unsupported index snapshot format version: {version}"
        )));
    }
    let payload_len = read_u64(bytes, &mut cursor)? as usize;
    let checksum = read_u32(bytes, &mut cursor)?;
    if bytes.len() - cursor != payload_len {
        return Err(DbError::protocol("index snapshot payload length mismatch"));
    }
    let payload = &bytes[cursor..];
    if simple_checksum(payload) != checksum {
        return Err(DbError::protocol("index snapshot checksum mismatch"));
    }

    let mut payload_cursor = 0;
    let entry_count = read_u64(payload, &mut payload_cursor)? as usize;
    let mut entries = BTreeMap::new();
    let mut row_ids_total = 0;
    for _ in 0..entry_count {
        let key = decode_key(payload, &mut payload_cursor)?;
        let row_count = read_u64(payload, &mut payload_cursor)? as usize;
        let mut row_ids = Vec::with_capacity(row_count);
        for _ in 0..row_count {
            row_ids.push(read_u64(payload, &mut payload_cursor)?);
        }
        row_ids_total += row_ids.len();
        entries.insert(key, row_ids);
    }
    if payload_cursor != payload.len() {
        return Err(DbError::protocol("index snapshot has trailing bytes"));
    }
    Ok((
        entries,
        IndexSnapshotStats { keys: entry_count, row_ids: row_ids_total, bytes: bytes.len() as u64 },
    ))
}

fn encode_key(out: &mut Vec<u8>, key: &IndexKey) -> Result<()> {
    match key {
        IndexKey::Null => out.push(0),
        IndexKey::Parameter(value) => {
            out.push(1);
            write_u64(out, *value as u64);
        }
        IndexKey::SmallInt(value) => {
            out.push(2);
            out.extend_from_slice(&value.to_be_bytes());
        }
        IndexKey::Integer(value) => {
            out.push(3);
            out.extend_from_slice(&value.to_be_bytes());
        }
        IndexKey::BigInt(value) => {
            out.push(4);
            out.extend_from_slice(&value.to_be_bytes());
        }
        IndexKey::Real(value) => {
            out.push(5);
            out.extend_from_slice(&value.to_be_bytes());
        }
        IndexKey::Double(value) => {
            out.push(6);
            out.extend_from_slice(&value.to_be_bytes());
        }
        IndexKey::Numeric(value) => write_string_key(out, 7, value)?,
        IndexKey::Boolean(value) => {
            out.push(8);
            out.push(u8::from(*value));
        }
        IndexKey::Text(value) => write_string_key(out, 9, value)?,
        IndexKey::Date(value) => write_string_key(out, 10, value)?,
        IndexKey::Timestamp(value) => write_string_key(out, 11, value)?,
        IndexKey::Binary(value) => {
            out.push(12);
            write_bytes(out, value)?;
        }
        IndexKey::Json(value) => write_string_key(out, 13, value)?,
        IndexKey::Uuid(value) => write_string_key(out, 14, value)?,
    }
    Ok(())
}

fn decode_key(bytes: &[u8], cursor: &mut usize) -> Result<IndexKey> {
    let tag = read_u8(bytes, cursor)?;
    Ok(match tag {
        0 => IndexKey::Null,
        1 => IndexKey::Parameter(read_u64(bytes, cursor)? as usize),
        2 => IndexKey::SmallInt(read_i16(bytes, cursor)?),
        3 => IndexKey::Integer(read_i32(bytes, cursor)?),
        4 => IndexKey::BigInt(read_i64(bytes, cursor)?),
        5 => IndexKey::Real(read_u32(bytes, cursor)?),
        6 => IndexKey::Double(read_u64(bytes, cursor)?),
        7 => IndexKey::Numeric(read_string(bytes, cursor)?),
        8 => IndexKey::Boolean(read_u8(bytes, cursor)? != 0),
        9 => IndexKey::Text(read_string(bytes, cursor)?),
        10 => IndexKey::Date(read_string(bytes, cursor)?),
        11 => IndexKey::Timestamp(read_string(bytes, cursor)?),
        12 => IndexKey::Binary(read_bytes(bytes, cursor)?),
        13 => IndexKey::Json(read_string(bytes, cursor)?),
        14 => IndexKey::Uuid(read_string(bytes, cursor)?),
        _ => return Err(DbError::protocol(format!("unknown index key tag: {tag}"))),
    })
}

fn write_string_key(out: &mut Vec<u8>, tag: u8, value: &str) -> Result<()> {
    out.push(tag);
    write_bytes(out, value.as_bytes())
}

fn write_bytes(out: &mut Vec<u8>, value: &[u8]) -> Result<()> {
    write_u64(out, value.len() as u64);
    out.extend_from_slice(value);
    Ok(())
}

fn write_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn read_u8(bytes: &[u8], cursor: &mut usize) -> Result<u8> {
    if bytes.len() - *cursor < 1 {
        return Err(DbError::protocol("index snapshot ended early"));
    }
    let value = bytes[*cursor];
    *cursor += 1;
    Ok(value)
}

fn read_u32(bytes: &[u8], cursor: &mut usize) -> Result<u32> {
    if bytes.len() - *cursor < 4 {
        return Err(DbError::protocol("index snapshot ended early"));
    }
    let mut out = [0_u8; 4];
    out.copy_from_slice(&bytes[*cursor..*cursor + 4]);
    *cursor += 4;
    Ok(u32::from_be_bytes(out))
}

fn read_u64(bytes: &[u8], cursor: &mut usize) -> Result<u64> {
    if bytes.len() - *cursor < 8 {
        return Err(DbError::protocol("index snapshot ended early"));
    }
    let mut out = [0_u8; 8];
    out.copy_from_slice(&bytes[*cursor..*cursor + 8]);
    *cursor += 8;
    Ok(u64::from_be_bytes(out))
}

fn read_i16(bytes: &[u8], cursor: &mut usize) -> Result<i16> {
    if bytes.len() - *cursor < 2 {
        return Err(DbError::protocol("index snapshot ended early"));
    }
    let mut out = [0_u8; 2];
    out.copy_from_slice(&bytes[*cursor..*cursor + 2]);
    *cursor += 2;
    Ok(i16::from_be_bytes(out))
}

fn read_i32(bytes: &[u8], cursor: &mut usize) -> Result<i32> {
    if bytes.len() - *cursor < 4 {
        return Err(DbError::protocol("index snapshot ended early"));
    }
    let mut out = [0_u8; 4];
    out.copy_from_slice(&bytes[*cursor..*cursor + 4]);
    *cursor += 4;
    Ok(i32::from_be_bytes(out))
}

fn read_i64(bytes: &[u8], cursor: &mut usize) -> Result<i64> {
    if bytes.len() - *cursor < 8 {
        return Err(DbError::protocol("index snapshot ended early"));
    }
    let mut out = [0_u8; 8];
    out.copy_from_slice(&bytes[*cursor..*cursor + 8]);
    *cursor += 8;
    Ok(i64::from_be_bytes(out))
}

fn read_bytes(bytes: &[u8], cursor: &mut usize) -> Result<Vec<u8>> {
    let len = read_u64(bytes, cursor)? as usize;
    if bytes.len() - *cursor < len {
        return Err(DbError::protocol("index snapshot ended early"));
    }
    let out = bytes[*cursor..*cursor + len].to_vec();
    *cursor += len;
    Ok(out)
}

fn read_string(bytes: &[u8], cursor: &mut usize) -> Result<String> {
    String::from_utf8(read_bytes(bytes, cursor)?)
        .map_err(|_| DbError::protocol("index snapshot string is invalid UTF-8"))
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

    #[test]
    fn persists_and_loads_snapshot() {
        let path = std::env::temp_dir().join(format!(
            "db-index-snapshot-{}.idx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time")
                .as_nanos()
        ));
        let index = BTreeIndex::new();
        index.insert(&Value::Integer(7), 1).expect("insert one");
        index.insert(&Value::Text("seven".to_string()), 2).expect("insert two");
        let stats = index.save_snapshot(&path).expect("save");
        assert_eq!(stats.row_ids, 2);

        let (loaded, loaded_stats) = BTreeIndex::load_from_snapshot(&path).expect("load");
        assert_eq!(loaded_stats.row_ids, 2);
        assert_eq!(loaded.lookup_eq(&Value::Integer(7)).expect("lookup"), vec![1]);
        assert_eq!(loaded.lookup_eq(&Value::Text("seven".to_string())).expect("lookup"), vec![2]);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_corrupt_snapshot_checksum() {
        let path = std::env::temp_dir().join(format!(
            "db-index-corrupt-{}.idx",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time")
                .as_nanos()
        ));
        let index = BTreeIndex::new();
        index.insert(&Value::Integer(7), 1).expect("insert");
        index.save_snapshot(&path).expect("save");
        let mut bytes = std::fs::read(&path).expect("read");
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        std::fs::write(&path, bytes).expect("write corrupt");
        assert!(BTreeIndex::load_from_snapshot(&path).is_err());
        let _ = std::fs::remove_file(path);
    }
}
