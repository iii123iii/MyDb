use db_buffer::PageStore;
use db_common::{DbError, Result};
use db_mvcc::{SYSTEM_TXN_ID, VersionedRow};
use db_types::{Row, Value};

const MVCC_RECORD_MAGIC: &[u8; 4] = b"MVCC";

fn serialize_row(row: &Row) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(row.values.len() as u32).to_be_bytes());
    for value in &row.values {
        match value {
            Value::Parameter(_) => {
                unreachable!("unbound parameter cannot be stored as a row value")
            }
            Value::Null => out.push(0),
            Value::SmallInt(inner) => {
                out.push(5);
                out.extend_from_slice(&inner.to_be_bytes());
            }
            Value::Integer(inner) => {
                out.push(1);
                out.extend_from_slice(&inner.to_be_bytes());
            }
            Value::BigInt(inner) => {
                out.push(2);
                out.extend_from_slice(&inner.to_be_bytes());
            }
            Value::Boolean(inner) => {
                out.push(3);
                out.push(u8::from(*inner));
            }
            Value::Text(inner) => {
                out.push(4);
                out.extend_from_slice(&(inner.len() as u32).to_be_bytes());
                out.extend_from_slice(inner.as_bytes());
            }
            Value::Real(inner) => {
                out.push(6);
                out.extend_from_slice(&inner.to_bits().to_be_bytes());
            }
            Value::Double(inner) => {
                out.push(7);
                out.extend_from_slice(&inner.to_bits().to_be_bytes());
            }
            Value::Numeric(inner)
            | Value::Date(inner)
            | Value::Timestamp(inner)
            | Value::Json(inner)
            | Value::Uuid(inner) => {
                let tag = match value {
                    Value::Numeric(_) => 8,
                    Value::Date(_) => 9,
                    Value::Timestamp(_) => 10,
                    Value::Json(_) => 12,
                    Value::Uuid(_) => 13,
                    _ => unreachable!(),
                };
                out.push(tag);
                out.extend_from_slice(&(inner.len() as u32).to_be_bytes());
                out.extend_from_slice(inner.as_bytes());
            }
            Value::Binary(inner) => {
                out.push(11);
                out.extend_from_slice(&(inner.len() as u32).to_be_bytes());
                out.extend_from_slice(inner);
            }
        }
    }
    out
}

pub(crate) fn serialize_versioned_row(row: &VersionedRow) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MVCC_RECORD_MAGIC);
    out.extend_from_slice(&row.created_by.to_be_bytes());
    match row.deleted_by {
        Some(txn_id) => {
            out.push(1);
            out.extend_from_slice(&txn_id.to_be_bytes());
        }
        None => out.push(0),
    }
    out.extend_from_slice(&serialize_row(&row.row));
    out
}

pub(crate) fn deserialize_versioned_row(bytes: &[u8]) -> Result<VersionedRow> {
    if !bytes.starts_with(MVCC_RECORD_MAGIC) {
        return Ok(VersionedRow {
            created_by: SYSTEM_TXN_ID,
            deleted_by: None,
            row: deserialize_row(bytes)?,
        });
    }

    let mut offset = MVCC_RECORD_MAGIC.len();
    let created_by = read_u64(bytes, &mut offset)?;
    let deleted_by = match read_u8(bytes, &mut offset)? {
        0 => None,
        1 => Some(read_u64(bytes, &mut offset)?),
        _ => return Err(DbError::protocol("unknown mvcc delete tag")),
    };
    let row = deserialize_row(&bytes[offset..])?;
    Ok(VersionedRow { created_by, deleted_by, row })
}

pub(crate) fn read_versioned_records(store: &PageStore) -> Result<Vec<VersionedRow>> {
    store.read_all_records()?.into_iter().map(|record| deserialize_versioned_row(&record)).collect()
}

pub(crate) fn for_each_versioned_record<F>(store: &PageStore, mut visit: F) -> Result<()>
where
    F: FnMut(VersionedRow) -> Result<()>,
{
    store.for_each_record(|record| visit(deserialize_versioned_row(&record)?))
}

pub(crate) fn persist_versioned_records(store: &PageStore, rows: &[VersionedRow]) -> Result<()> {
    store.truncate()?;
    for row in rows {
        store.append_record(&serialize_versioned_row(row))?;
    }
    Ok(())
}

fn deserialize_row(bytes: &[u8]) -> Result<Row> {
    let mut offset = 0;
    let count = read_u32(bytes, &mut offset)? as usize;
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        let tag = read_u8(bytes, &mut offset)?;
        let value = match tag {
            0 => Value::Null,
            1 => Value::Integer(read_i32(bytes, &mut offset)?),
            2 => Value::BigInt(read_i64(bytes, &mut offset)?),
            3 => Value::Boolean(read_u8(bytes, &mut offset)? != 0),
            4 => {
                let len = read_u32(bytes, &mut offset)? as usize;
                let slice = read_slice(bytes, &mut offset, len)?;
                Value::Text(
                    String::from_utf8(slice.to_vec())
                        .map_err(|_| DbError::protocol("row text contains invalid UTF-8"))?,
                )
            }
            5 => Value::SmallInt(read_i16(bytes, &mut offset)?),
            6 => Value::Real(f32::from_bits(read_u32(bytes, &mut offset)?)),
            7 => Value::Double(f64::from_bits(read_u64(bytes, &mut offset)?)),
            8 => Value::Numeric(read_utf8_value(bytes, &mut offset, "numeric")?),
            9 => Value::Date(read_utf8_value(bytes, &mut offset, "date")?),
            10 => Value::Timestamp(read_utf8_value(bytes, &mut offset, "timestamp")?),
            11 => {
                let len = read_u32(bytes, &mut offset)? as usize;
                Value::Binary(read_slice(bytes, &mut offset, len)?.to_vec())
            }
            12 => Value::Json(read_utf8_value(bytes, &mut offset, "json")?),
            13 => Value::Uuid(read_utf8_value(bytes, &mut offset, "uuid")?),
            _ => return Err(DbError::protocol("unknown row value tag")),
        };
        values.push(value);
    }
    Ok(Row { values })
}

fn read_utf8_value(bytes: &[u8], offset: &mut usize, label: &str) -> Result<String> {
    let len = read_u32(bytes, offset)? as usize;
    let slice = read_slice(bytes, offset, len)?;
    String::from_utf8(slice.to_vec())
        .map_err(|_| DbError::protocol(format!("row {label} contains invalid UTF-8")))
}

fn read_slice<'a>(bytes: &'a [u8], offset: &mut usize, len: usize) -> Result<&'a [u8]> {
    let end =
        (*offset).checked_add(len).ok_or_else(|| DbError::protocol("row byte offset overflow"))?;
    if end > bytes.len() {
        return Err(DbError::protocol("row bytes ended unexpectedly"));
    }
    let slice = &bytes[*offset..end];
    *offset = end;
    Ok(slice)
}

fn read_u8(bytes: &[u8], offset: &mut usize) -> Result<u8> {
    Ok(read_slice(bytes, offset, 1)?[0])
}

fn read_u32(bytes: &[u8], offset: &mut usize) -> Result<u32> {
    let slice = read_slice(bytes, offset, 4)?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64(bytes: &[u8], offset: &mut usize) -> Result<u64> {
    let slice = read_slice(bytes, offset, 8)?;
    Ok(u64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn read_i32(bytes: &[u8], offset: &mut usize) -> Result<i32> {
    let slice = read_slice(bytes, offset, 4)?;
    Ok(i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_i16(bytes: &[u8], offset: &mut usize) -> Result<i16> {
    let slice = read_slice(bytes, offset, 2)?;
    Ok(i16::from_be_bytes([slice[0], slice[1]]))
}

fn read_i64(bytes: &[u8], offset: &mut usize) -> Result<i64> {
    let slice = read_slice(bytes, offset, 8)?;
    Ok(i64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}
