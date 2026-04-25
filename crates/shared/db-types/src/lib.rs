use db_common::{DbError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnType {
    SmallInt,
    Integer,
    BigInt,
    Real,
    Double,
    Numeric,
    Boolean,
    Text,
    Date,
    Timestamp,
    Binary,
    Json,
    Uuid,
    Null,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnSchema {
    pub name: String,
    pub column_type: ColumnType,
    pub nullable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Parameter(usize),
    Null,
    SmallInt(i16),
    Integer(i32),
    BigInt(i64),
    Real(f32),
    Double(f64),
    Numeric(String),
    Boolean(bool),
    Text(String),
    Date(String),
    Timestamp(String),
    Binary(Vec<u8>),
    Json(String),
    Uuid(String),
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
            4 => Ok(Self::SmallInt),
            5 => Ok(Self::Real),
            6 => Ok(Self::Double),
            7 => Ok(Self::Numeric),
            8 => Ok(Self::Date),
            9 => Ok(Self::Timestamp),
            10 => Ok(Self::Binary),
            11 => Ok(Self::Json),
            12 => Ok(Self::Uuid),
            13 => Ok(Self::Null),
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
            ColumnType::SmallInt => 4,
            ColumnType::Real => 5,
            ColumnType::Double => 6,
            ColumnType::Numeric => 7,
            ColumnType::Date => 8,
            ColumnType::Timestamp => 9,
            ColumnType::Binary => 10,
            ColumnType::Json => 11,
            ColumnType::Uuid => 12,
            ColumnType::Null => 13,
        }
    }
}
