struct ReplicationLogRecord {
    table: String,
    leader_id: u64,
    payload: Vec<u8>,
}

type PageDirectorySnapshot = HashMap<String, Vec<Vec<u8>>>;

fn snapshot_page_directory(page_dir: &Path) -> Result<PageDirectorySnapshot> {
    let mut snapshot = HashMap::new();
    if !page_dir.exists() {
        return Ok(snapshot);
    }

    for entry in fs::read_dir(page_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("pages") {
            continue;
        }

        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| DbError::protocol("table page file name is invalid UTF-8"))?
            .to_string();
        let bytes = fs::read(&path)?;
        if bytes.len() % PAGE_SIZE != 0 {
            return Err(DbError::protocol("page file has a non-page-aligned tail"));
        }
        let pages = bytes.chunks(PAGE_SIZE).map(|page| page.to_vec()).collect();
        snapshot.insert(file_name, pages);
    }

    Ok(snapshot)
}

fn append_before_images(
    log: &OperationLog,
    entry_id: LogEntryId,
    snapshot: &PageDirectorySnapshot,
) -> Result<()> {
    let mut files = snapshot.keys().cloned().collect::<Vec<_>>();
    files.sort();
    for file_name in files {
        let pages = &snapshot[&file_name];
        for (page_id, page) in pages.iter().enumerate() {
            log.append_page_before_image(entry_id, &file_name, page_id as u64, Some(page))?;
        }
    }
    Ok(())
}

fn append_changed_after_images(
    log: &OperationLog,
    entry_id: LogEntryId,
    before: &PageDirectorySnapshot,
    after: &PageDirectorySnapshot,
) -> Result<()> {
    let mut files = BTreeSet::new();
    files.extend(before.keys().cloned());
    files.extend(after.keys().cloned());

    for file_name in files {
        let before_pages = before.get(&file_name).map(Vec::as_slice).unwrap_or(&[]);
        let after_pages = after.get(&file_name).map(Vec::as_slice).unwrap_or(&[]);
        let page_count = before_pages.len().max(after_pages.len());
        for page_id in 0..page_count {
            let before_page = before_pages.get(page_id);
            let after_page = after_pages.get(page_id);
            if before_page == after_page {
                continue;
            }
            log.append_page_after_image(
                entry_id,
                &file_name,
                page_id as u64,
                after_page.map(Vec::as_slice),
            )?;
        }
    }

    Ok(())
}

fn shard_map_for_cluster(local_node_id: u64, cluster_nodes: &HashMap<u64, String>) -> ShardMap {
    if cluster_nodes.is_empty() {
        return ShardMap::new(DEFAULT_SHARD_COUNT, vec![local_node_id]);
    }
    let mut nodes = cluster_nodes.keys().copied().collect::<Vec<_>>();
    nodes.sort_unstable();
    ShardMap::new(DEFAULT_SHARD_COUNT, nodes)
}
