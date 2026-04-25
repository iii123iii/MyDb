fn write_value(out: &mut Vec<u8>, value: &Value) -> Result<()> {
    match value {
        Value::Parameter(_) => {
            return Err(DbError::invalid_input("unbound parameter cannot be persisted in catalog"));
        }
        Value::Null => out.push(0),
        Value::SmallInt(value) => {
            out.push(1);
            out.extend_from_slice(&value.to_be_bytes());
        }
        Value::Integer(value) => {
            out.push(2);
            out.extend_from_slice(&value.to_be_bytes());
        }
        Value::BigInt(value) => {
            out.push(3);
            out.extend_from_slice(&value.to_be_bytes());
        }
        Value::Real(value) => {
            out.push(4);
            out.extend_from_slice(&value.to_bits().to_be_bytes());
        }
        Value::Double(value) => {
            out.push(5);
            out.extend_from_slice(&value.to_bits().to_be_bytes());
        }
        Value::Numeric(value) => {
            out.push(6);
            write_string(out, value)?;
        }
        Value::Boolean(value) => {
            out.push(7);
            out.push(u8::from(*value));
        }
        Value::Text(value) => {
            out.push(8);
            write_string(out, value)?;
        }
        Value::Date(value) => {
            out.push(9);
            write_string(out, value)?;
        }
        Value::Timestamp(value) => {
            out.push(10);
            write_string(out, value)?;
        }
        Value::Binary(value) => {
            out.push(11);
            out.extend_from_slice(&(value.len() as u32).to_be_bytes());
            out.extend_from_slice(value);
        }
        Value::Json(value) => {
            out.push(12);
            write_string(out, value)?;
        }
        Value::Uuid(value) => {
            out.push(13);
            write_string(out, value)?;
        }
    }
    Ok(())
}

fn read_value(bytes: &[u8], offset: &mut usize) -> Result<Value> {
    Ok(match read_u8(bytes, offset)? {
        0 => Value::Null,
        1 => Value::SmallInt(i16::from_be_bytes(read_array(bytes, offset)?)),
        2 => Value::Integer(i32::from_be_bytes(read_array(bytes, offset)?)),
        3 => Value::BigInt(i64::from_be_bytes(read_array(bytes, offset)?)),
        4 => Value::Real(f32::from_bits(u32::from_be_bytes(read_array(bytes, offset)?))),
        5 => Value::Double(f64::from_bits(u64::from_be_bytes(read_array(bytes, offset)?))),
        6 => Value::Numeric(read_string(bytes, offset)?),
        7 => Value::Boolean(read_u8(bytes, offset)? != 0),
        8 => Value::Text(read_string(bytes, offset)?),
        9 => Value::Date(read_string(bytes, offset)?),
        10 => Value::Timestamp(read_string(bytes, offset)?),
        11 => {
            let len = read_u32(bytes, offset)? as usize;
            Value::Binary(read_slice(bytes, offset, len)?.to_vec())
        }
        12 => Value::Json(read_string(bytes, offset)?),
        13 => Value::Uuid(read_string(bytes, offset)?),
        _ => return Err(DbError::protocol("catalog metadata has invalid value tag")),
    })
}

fn read_array<const N: usize>(bytes: &[u8], offset: &mut usize) -> Result<[u8; N]> {
    let slice = read_slice(bytes, offset, N)?;
    let mut out = [0_u8; N];
    out.copy_from_slice(slice);
    Ok(out)
}
