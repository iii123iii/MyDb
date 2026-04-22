use db_common::{DbError, Result};
use db_types::{ColumnSchema, ColumnType};

use crate::TableDefinition;

pub(crate) fn encode_tables<'a>(
    tables: impl Iterator<Item = &'a TableDefinition>,
) -> Result<Vec<u8>> {
    let tables: Vec<_> = tables.cloned().collect();
    let mut out = Vec::new();
    out.extend_from_slice(
        &u32::try_from(tables.len())
            .map_err(|_| DbError::invalid_input("too many tables for catalog persistence"))?
            .to_be_bytes(),
    );
    for table in tables {
        write_string(&mut out, &table.name)?;
        out.extend_from_slice(
            &u32::try_from(table.columns.len())
                .map_err(|_| DbError::invalid_input("too many columns for catalog persistence"))?
                .to_be_bytes(),
        );
        for column in table.columns {
            write_string(&mut out, &column.name)?;
            out.push(u8::from(column.column_type));
            out.push(u8::from(column.nullable));
        }
    }
    Ok(out)
}

pub(crate) fn decode_tables(bytes: &[u8]) -> Result<Vec<TableDefinition>> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }

    let mut offset = 0;
    let table_count = read_u32(bytes, &mut offset)? as usize;
    let mut tables = Vec::with_capacity(table_count);
    for _ in 0..table_count {
        let name = read_string(bytes, &mut offset)?;
        let column_count = read_u32(bytes, &mut offset)? as usize;
        let mut columns = Vec::with_capacity(column_count);
        for _ in 0..column_count {
            let column_name = read_string(bytes, &mut offset)?;
            let column_type = ColumnType::try_from(read_u8(bytes, &mut offset)?)?;
            let nullable = read_u8(bytes, &mut offset)? != 0;
            columns.push(ColumnSchema { name: column_name, column_type, nullable });
        }
        tables.push(TableDefinition { name, columns });
    }
    if offset != bytes.len() {
        return Err(DbError::protocol("catalog metadata has trailing bytes"));
    }
    Ok(tables)
}

fn write_string(out: &mut Vec<u8>, value: &str) -> Result<()> {
    out.extend_from_slice(
        &u32::try_from(value.len())
            .map_err(|_| DbError::invalid_input("catalog string too large"))?
            .to_be_bytes(),
    );
    out.extend_from_slice(value.as_bytes());
    Ok(())
}

fn read_slice<'a>(bytes: &'a [u8], offset: &mut usize, len: usize) -> Result<&'a [u8]> {
    let end = (*offset)
        .checked_add(len)
        .ok_or_else(|| DbError::protocol("catalog metadata offset overflow"))?;
    if end > bytes.len() {
        return Err(DbError::protocol("catalog metadata ended unexpectedly"));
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

fn read_string(bytes: &[u8], offset: &mut usize) -> Result<String> {
    let len = read_u32(bytes, offset)? as usize;
    let slice = read_slice(bytes, offset, len)?;
    String::from_utf8(slice.to_vec())
        .map_err(|_| DbError::protocol("catalog metadata contains invalid UTF-8"))
}
