use db_common::{DbError, Result};
use db_types::{ColumnSchema, ColumnType, Value};

use crate::{
    IndexDefinition, IndexKind, IndexPrefixStats, IndexStats, OptimizerStats, TableDefinition,
    TableStats,
};

const CATALOG_MAGIC_V2: &[u8; 4] = b"CAT2";
const CATALOG_MAGIC: &[u8; 4] = b"CAT3";

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CatalogSnapshot {
    pub tables: Vec<TableDefinition>,
    pub indexes: Vec<IndexDefinition>,
    pub stats: OptimizerStats,
}

pub(crate) fn encode_catalog<'a>(
    tables: impl Iterator<Item = &'a TableDefinition>,
    indexes: impl Iterator<Item = &'a IndexDefinition>,
    stats: &OptimizerStats,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.extend_from_slice(CATALOG_MAGIC);
    encode_tables(&mut out, tables)?;
    let indexes: Vec<_> = indexes.cloned().collect();
    out.extend_from_slice(
        &u32::try_from(indexes.len())
            .map_err(|_| DbError::invalid_input("too many indexes for catalog persistence"))?
            .to_be_bytes(),
    );
    for index in indexes {
        write_string(&mut out, &index.name)?;
        write_string(&mut out, &index.table)?;
        write_string(&mut out, &index.column)?;
        out.push(u8::from(index.unique));
        out.push(match index.kind {
            IndexKind::Secondary => 0,
            IndexKind::PrimaryKey => 1,
        });
    }
    encode_stats(&mut out, stats)?;
    Ok(out)
}

pub(crate) fn decode_catalog(bytes: &[u8]) -> Result<CatalogSnapshot> {
    if bytes.is_empty() {
        return Ok(CatalogSnapshot {
            tables: Vec::new(),
            indexes: Vec::new(),
            stats: OptimizerStats::default(),
        });
    }
    let mut offset = 0;
    let is_v2 = bytes.len() >= CATALOG_MAGIC_V2.len()
        && &bytes[..CATALOG_MAGIC_V2.len()] == CATALOG_MAGIC_V2;
    let is_v3 =
        bytes.len() >= CATALOG_MAGIC.len() && &bytes[..CATALOG_MAGIC.len()] == CATALOG_MAGIC;
    if !is_v2 && !is_v3 {
        return Err(DbError::protocol("catalog metadata is not v2/v3"));
    }
    offset += CATALOG_MAGIC.len();
    let tables = decode_tables(bytes, &mut offset)?;
    let index_count = read_u32(bytes, &mut offset)? as usize;
    let mut indexes = Vec::with_capacity(index_count);
    for _ in 0..index_count {
        let name = read_string(bytes, &mut offset)?;
        let table = read_string(bytes, &mut offset)?;
        let column = read_string(bytes, &mut offset)?;
        let unique = read_u8(bytes, &mut offset)? != 0;
        let kind = match read_u8(bytes, &mut offset)? {
            0 => IndexKind::Secondary,
            1 => IndexKind::PrimaryKey,
            _ => return Err(DbError::protocol("catalog metadata has invalid index kind")),
        };
        indexes.push(IndexDefinition { name, table, column, unique, kind });
    }
    let stats = if is_v3 { decode_stats(bytes, &mut offset)? } else { OptimizerStats::default() };
    if offset != bytes.len() {
        return Err(DbError::protocol("catalog metadata has trailing bytes"));
    }
    Ok(CatalogSnapshot { tables, indexes, stats })
}
