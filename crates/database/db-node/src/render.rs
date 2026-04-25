use db_client_rust::{ResultSet, Value};

pub(crate) fn print_result_set(result: &ResultSet) {
    if result.columns.is_empty() {
        println!("OK ({} rows affected)", result.affected_rows);
        return;
    }

    println!("{}", render_result_set(result));
    println!("{} row(s)", result.rows.len());
}

pub(crate) fn render_result_set(result: &ResultSet) -> String {
    let headers: Vec<String> = result.columns.iter().map(|column| column.name.clone()).collect();
    let rows: Vec<Vec<String>> =
        result.rows.iter().map(|row| row.values.iter().map(render_value).collect()).collect();

    let mut widths: Vec<usize> = headers.iter().map(String::len).collect();
    for row in &rows {
        for (index, value) in row.iter().enumerate() {
            widths[index] = widths[index].max(value.len());
        }
    }

    let mut lines = Vec::with_capacity(rows.len() + 4);
    lines.push(render_separator(&widths));
    lines.push(render_row(&headers, &widths));
    lines.push(render_separator(&widths));
    for row in rows {
        lines.push(render_row(&row, &widths));
    }
    lines.push(render_separator(&widths));
    lines.join("\n")
}

fn render_separator(widths: &[usize]) -> String {
    let mut line = String::new();
    line.push('+');
    for width in widths {
        line.push_str(&"-".repeat(*width + 2));
        line.push('+');
    }
    line
}

fn render_row(values: &[String], widths: &[usize]) -> String {
    let mut line = String::new();
    line.push('|');
    for (value, width) in values.iter().zip(widths.iter()) {
        line.push(' ');
        line.push_str(value);
        line.push_str(&" ".repeat(width.saturating_sub(value.len()) + 1));
        line.push('|');
    }
    line
}

fn render_value(value: &Value) -> String {
    match value {
        Value::Parameter(index) => format!("${index}"),
        Value::Null => "NULL".to_string(),
        Value::SmallInt(value) => value.to_string(),
        Value::Integer(value) => value.to_string(),
        Value::BigInt(value) => value.to_string(),
        Value::Real(value) => value.to_string(),
        Value::Double(value) => value.to_string(),
        Value::Numeric(value)
        | Value::Date(value)
        | Value::Timestamp(value)
        | Value::Json(value)
        | Value::Uuid(value) => value.clone(),
        Value::Binary(value) => format!("{value:?}"),
        Value::Boolean(value) => value.to_string(),
        Value::Text(value) => value.clone(),
    }
}
