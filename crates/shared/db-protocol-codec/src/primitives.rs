fn write_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn write_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn write_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn write_bool(out: &mut Vec<u8>, value: bool) {
    out.push(u8::from(value));
}

fn write_string(out: &mut Vec<u8>, value: &str) -> Result<()> {
    let bytes = value.as_bytes();
    let len = u32::try_from(bytes.len())
        .map_err(|_| DbError::invalid_input("string too large for protocol payload"))?;
    write_u32(out, len);
    out.extend_from_slice(bytes);
    Ok(())
}

fn write_column_schema(out: &mut Vec<u8>, column: &ColumnSchema) -> Result<()> {
    write_string(out, &column.name)?;
    out.push(column.column_type.into());
    write_bool(out, column.nullable);
    Ok(())
}

fn write_row(out: &mut Vec<u8>, row: &Row) -> Result<()> {
    write_u32(out, row.values.len() as u32);
    for value in &row.values {
        match value {
            Value::Parameter(_) => {
                return Err(DbError::invalid_input("unbound parameter cannot be encoded"));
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
                write_bool(out, *inner);
            }
            Value::Text(inner) => {
                out.push(4);
                write_string(out, inner)?;
            }
            Value::Real(inner) => {
                out.push(6);
                out.extend_from_slice(&inner.to_bits().to_be_bytes());
            }
            Value::Double(inner) => {
                out.push(7);
                out.extend_from_slice(&inner.to_bits().to_be_bytes());
            }
            Value::Numeric(inner) => {
                out.push(8);
                write_string(out, inner)?;
            }
            Value::Date(inner) => {
                out.push(9);
                write_string(out, inner)?;
            }
            Value::Timestamp(inner) => {
                out.push(10);
                write_string(out, inner)?;
            }
            Value::Binary(inner) => {
                out.push(11);
                write_u32(out, inner.len() as u32);
                out.extend_from_slice(inner);
            }
            Value::Json(inner) => {
                out.push(12);
                write_string(out, inner)?;
            }
            Value::Uuid(inner) => {
                out.push(13);
                write_string(out, inner)?;
            }
        }
    }
    Ok(())
}
