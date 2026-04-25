fn encode_stats(out: &mut Vec<u8>, stats: &OptimizerStats) -> Result<()> {
    out.extend_from_slice(
        &u32::try_from(stats.tables.len())
            .map_err(|_| DbError::invalid_input("too many table stats"))?
            .to_be_bytes(),
    );
    for (table, stats) in &stats.tables {
        write_string(out, table)?;
        write_u64(out, stats.row_count);
    }
    out.extend_from_slice(
        &u32::try_from(stats.indexes.len())
            .map_err(|_| DbError::invalid_input("too many index stats"))?
            .to_be_bytes(),
    );
    for (index, stats) in &stats.indexes {
        write_string(out, index)?;
        write_u64(out, stats.row_count);
        out.extend_from_slice(
            &u32::try_from(stats.prefixes.len())
                .map_err(|_| DbError::invalid_input("too many index prefix stats"))?
                .to_be_bytes(),
        );
        for prefix in &stats.prefixes {
            out.extend_from_slice(
                &u32::try_from(prefix.prefix_len)
                    .map_err(|_| DbError::invalid_input("index prefix too large"))?
                    .to_be_bytes(),
            );
            write_u64(out, prefix.distinct_count);
            write_u64(out, prefix.null_count);
            write_optional_value(out, prefix.min.as_ref())?;
            write_optional_value(out, prefix.max.as_ref())?;
        }
    }
    Ok(())
}

fn decode_stats(bytes: &[u8], offset: &mut usize) -> Result<OptimizerStats> {
    let mut stats = OptimizerStats::default();
    let table_count = read_u32(bytes, offset)? as usize;
    for _ in 0..table_count {
        let table = read_string(bytes, offset)?;
        let row_count = read_u64(bytes, offset)?;
        stats.tables.insert(table, TableStats { row_count });
    }
    let index_count = read_u32(bytes, offset)? as usize;
    for _ in 0..index_count {
        let index = read_string(bytes, offset)?;
        let row_count = read_u64(bytes, offset)?;
        let prefix_count = read_u32(bytes, offset)? as usize;
        let mut prefixes = Vec::with_capacity(prefix_count);
        for _ in 0..prefix_count {
            prefixes.push(IndexPrefixStats {
                prefix_len: read_u32(bytes, offset)? as usize,
                distinct_count: read_u64(bytes, offset)?,
                null_count: read_u64(bytes, offset)?,
                min: read_optional_value(bytes, offset)?,
                max: read_optional_value(bytes, offset)?,
            });
        }
        stats.indexes.insert(index, IndexStats { row_count, prefixes });
    }
    Ok(stats)
}
