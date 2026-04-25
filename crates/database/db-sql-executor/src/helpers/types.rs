#[derive(Debug, Clone)]
pub(crate) struct WorkingColumn {
    pub(crate) schema: ColumnSchema,
    pub(crate) table_name: String,
    pub(crate) table_alias: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct WorkingSet {
    pub(crate) columns: Vec<WorkingColumn>,
    pub(crate) rows: Vec<Row>,
    pub(crate) multiple_sources: bool,
}
