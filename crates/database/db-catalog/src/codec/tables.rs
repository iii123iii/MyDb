fn encode_tables<'a>(
    out: &mut Vec<u8>,
    tables: impl Iterator<Item = &'a TableDefinition>,
) -> Result<()> {
    let tables: Vec<_> = tables.cloned().collect();
    out.extend_from_slice(
        &u32::try_from(tables.len())
            .map_err(|_| DbError::invalid_input("too many tables for catalog persistence"))?
            .to_be_bytes(),
    );
    for table in tables {
        write_string(out, &table.name)?;
        out.extend_from_slice(
            &u32::try_from(table.columns.len())
                .map_err(|_| DbError::invalid_input("too many columns for catalog persistence"))?
                .to_be_bytes(),
        );
        for column in table.columns {
            write_string(out, &column.name)?;
            out.push(u8::from(column.column_type));
            out.push(u8::from(column.nullable));
        }
        out.extend_from_slice(
            &u32::try_from(table.column_defaults.len())
                .map_err(|_| DbError::invalid_input("too many column defaults"))?
                .to_be_bytes(),
        );
        for default_value in table.column_defaults {
            match default_value {
                Some(value) => {
                    out.push(1);
                    write_value(out, &value)?;
                }
                None => out.push(0),
            }
        }
        out.extend_from_slice(
            &u32::try_from(table.primary_key.len())
                .map_err(|_| DbError::invalid_input("too many primary-key columns"))?
                .to_be_bytes(),
        );
        for column in table.primary_key {
            write_string(out, &column)?;
        }
    }
    Ok(())
}

fn decode_tables(bytes: &[u8], offset: &mut usize) -> Result<Vec<TableDefinition>> {
    let table_count = read_u32(bytes, offset)? as usize;
    let mut tables = Vec::with_capacity(table_count);
    for _ in 0..table_count {
        let name = read_string(bytes, offset)?;
        let column_count = read_u32(bytes, offset)? as usize;
        let mut columns = Vec::with_capacity(column_count);
        for _ in 0..column_count {
            let column_name = read_string(bytes, offset)?;
            let column_type = ColumnType::try_from(read_u8(bytes, offset)?)?;
            let nullable = read_u8(bytes, offset)? != 0;
            columns.push(ColumnSchema { name: column_name, column_type, nullable });
        }
        let default_count = read_u32(bytes, offset)? as usize;
        if default_count != columns.len() {
            return Err(DbError::protocol("catalog default count does not match column count"));
        }
        let mut column_defaults = Vec::with_capacity(default_count);
        for _ in 0..default_count {
            column_defaults.push(if read_u8(bytes, offset)? == 0 {
                None
            } else {
                Some(read_value(bytes, offset)?)
            });
        }
        let pk_count = read_u32(bytes, offset)? as usize;
        let mut primary_key = Vec::with_capacity(pk_count);
        for _ in 0..pk_count {
            primary_key.push(read_string(bytes, offset)?);
        }
        tables.push(TableDefinition { name, columns, column_defaults, primary_key });
    }
    Ok(tables)
}
