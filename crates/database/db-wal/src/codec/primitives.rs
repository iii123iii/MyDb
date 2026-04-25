fn write_string(out: &mut Vec<u8>, value: &str) -> Result<()> {
    let bytes = value.as_bytes();
    let len = u32::try_from(bytes.len())
        .map_err(|_| DbError::invalid_input("distributed transaction state string too large"))?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

fn write_u64_list(out: &mut Vec<u8>, values: &[u64]) -> Result<()> {
    let len = u32::try_from(values.len())
        .map_err(|_| DbError::invalid_input("distributed transaction node list too large"))?;
    out.extend_from_slice(&len.to_be_bytes());
    for value in values {
        out.extend_from_slice(&value.to_be_bytes());
    }
    Ok(())
}

fn read_slice<'a>(bytes: &'a [u8], offset: &mut usize, len: usize) -> Result<&'a [u8]> {
    let end = (*offset)
        .checked_add(len)
        .ok_or_else(|| DbError::protocol("operation log offset overflow"))?;
    if end > bytes.len() {
        return Err(DbError::protocol("operation log ended unexpectedly"));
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

fn read_id(bytes: &[u8], offset: &mut usize) -> Result<[u8; ENTRY_ID_SIZE]> {
    let slice = read_slice(bytes, offset, ENTRY_ID_SIZE)?;
    let mut id = [0_u8; ENTRY_ID_SIZE];
    id.copy_from_slice(slice);
    Ok(id)
}

fn read_string(bytes: &[u8], offset: &mut usize) -> Result<String> {
    let len = read_u32(bytes, offset)? as usize;
    let slice = read_slice(bytes, offset, len)?;
    String::from_utf8(slice.to_vec())
        .map_err(|_| DbError::protocol("operation log contains invalid UTF-8"))
}

fn read_u64_list(bytes: &[u8], offset: &mut usize) -> Result<Vec<u64>> {
    let count = read_u32(bytes, offset)? as usize;
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        values.push(read_u64(bytes, offset)?);
    }
    Ok(values)
}
