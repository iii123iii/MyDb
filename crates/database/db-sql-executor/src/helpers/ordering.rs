pub(crate) fn apply_order_by(working_set: &mut WorkingSet, order_by: &[OrderByExpr]) -> Result<()> {
    if order_by.is_empty() {
        return Ok(());
    }
    let rules = order_by
        .iter()
        .map(|expr| {
            Ok((
                resolve_column_index(&working_set.columns, &expr.column, "ORDER BY")?,
                expr.asc,
                expr.nulls_first,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    working_set.rows.sort_by(|left, right| {
        for (index, asc, nulls_first) in &rules {
            let ordering =
                compare_sort_values(&left.values[*index], &right.values[*index], *nulls_first);
            let ordering = if *asc { ordering } else { ordering.reverse() };
            if ordering != Ordering::Equal {
                return ordering;
            }
        }
        Ordering::Equal
    });
    Ok(())
}

fn compare_sort_values(left: &Value, right: &Value, nulls_first: Option<bool>) -> Ordering {
    match (left, right) {
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => {
            if nulls_first.unwrap_or(false) {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        }
        (_, Value::Null) => {
            if nulls_first.unwrap_or(false) {
                Ordering::Greater
            } else {
                Ordering::Less
            }
        }
        _ => compare_ordering(left, right).unwrap_or(Ordering::Equal),
    }
}
