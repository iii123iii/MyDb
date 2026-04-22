use db_common::{DbError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnType {
    Integer,
    BigInt,
    Boolean,
    Text,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnSchema {
    pub name: String,
    pub column_type: ColumnType,
    pub nullable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Integer(i32),
    BigInt(i64),
    Boolean(bool),
    Text(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub values: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResultSet {
    pub columns: Vec<ColumnSchema>,
    pub rows: Vec<Row>,
    pub affected_rows: u64,
}

impl ResultSet {
    pub fn empty(affected_rows: u64) -> Self {
        Self { columns: Vec::new(), rows: Vec::new(), affected_rows }
    }
}

impl TryFrom<u8> for ColumnType {
    type Error = DbError;

    fn try_from(value: u8) -> Result<Self> {
        match value {
            0 => Ok(Self::Integer),
            1 => Ok(Self::BigInt),
            2 => Ok(Self::Boolean),
            3 => Ok(Self::Text),
            _ => Err(DbError::protocol(format!("unknown column type tag: {value}"))),
        }
    }
}

impl From<ColumnType> for u8 {
    fn from(value: ColumnType) -> Self {
        match value {
            ColumnType::Integer => 0,
            ColumnType::BigInt => 1,
            ColumnType::Boolean => 2,
            ColumnType::Text => 3,
        }
    }
}
