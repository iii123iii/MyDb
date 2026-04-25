impl Catalog {
    fn persist_catalog(
        &self,
        tables: &HashMap<String, TableDefinition>,
        indexes: &HashMap<String, IndexDefinition>,
    ) -> Result<()> {
        let Some(path) = &self.storage_path else {
            return Ok(());
        };

        let _guard =
            self.io_lock.lock().map_err(|_| DbError::invalid_state("catalog io lock poisoned"))?;
        let stats =
            self.stats.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        let bytes = encode_catalog(tables.values(), indexes.values(), &stats)?;
        let mut file = OpenOptions::new().write(true).truncate(true).open(path.as_path())?;
        file.write_all(&bytes)?;
        file.flush()?;
        file.sync_data()?;
        Ok(())
    }
}
