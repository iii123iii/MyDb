fn table_factor_name(relation: &TableFactor) -> Result<String> {
    Ok(parse_table_ref(relation)?.name)
}
