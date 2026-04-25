impl Default for DatabaseCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

fn block_on_coordinator<T, F>(future: F) -> Result<T>
where
    F: Future<Output = Result<T>>,
{
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.block_on(future)
    } else {
        let runtime = tokio::runtime::Runtime::new().map_err(|error| {
            DbError::invalid_state(format!("failed to build Tokio runtime: {error}"))
        })?;
        runtime.block_on(future)
    }
}
