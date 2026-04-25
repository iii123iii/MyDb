fn write_string(out: &mut Vec<u8>, value: &str) -> Result<()> {
    out.extend_from_slice(
        &u32::try_from(value.len())
            .map_err(|_| DbError::invalid_input("catalog string too large"))?
            .to_be_bytes(),
    );
    out.extend_from_slice(value.as_bytes());
    Ok(())
}

fn write_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn read_u64(bytes: &[u8], offset: &mut usize) -> Result<u64> {
    let slice = read_slice(bytes, offset, 8)?;
    Ok(u64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn write_optional_value(out: &mut Vec<u8>, value: Option<&Value>) -> Result<()> {
    match value {
        Some(value) => {
            out.push(1);
            write_value(out, value)
        }
        None => {
            out.push(0);
            Ok(())
        }
    }
}

fn read_optional_value(bytes: &[u8], offset: &mut usize) -> Result<Option<Value>> {
    Ok(if read_u8(bytes, offset)? == 0 { None } else { Some(read_value(bytes, offset)?) })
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
