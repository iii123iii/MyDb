fn merge_fanout_results(
    projection: &Projection,
    order_by: &[db_sql_parser::OrderByExpr],
    limit: Option<usize>,
    offset: Option<usize>,
    local: ResultSet,
    remotes: Vec<ResultSet>,
) -> Result<ResultSet> {
    let mut all_results = Vec::with_capacity(remotes.len() + 1);
    all_results.push(local);
    all_results.extend(remotes);

    if projection_has_aggregates(projection) {
        return merge_aggregate_results(projection, all_results);
    }

    let columns = all_results.first().map(|result| result.columns.clone()).unwrap_or_default();
    let mut rows = Vec::new();
    for result in all_results {
        rows.extend(result.rows);
    }
    if !order_by.is_empty() {
        sort_rows(&columns, &mut rows, order_by)?;
    }
    apply_offset_limit(&mut rows, offset, limit);
    Ok(ResultSet { columns, rows, affected_rows: 0 })
}
