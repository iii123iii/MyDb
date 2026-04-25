impl SqlExecutor {
    fn ensure_index_loaded(&self, index: &IndexDefinition) -> Result<BTreeIndex> {
        let mut indexes = self
            .indexes
            .write()
            .map_err(|_| DbError::invalid_state("index registry lock poisoned"))?;
        Ok(indexes.entry(index.name.clone()).or_insert_with(BTreeIndex::new).clone())
    }
}
