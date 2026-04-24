export enum ColumnType {
  Integer = 0,
  BigInt = 1,
  Boolean = 2,
  Text = 3,
  SmallInt = 4,
  Real = 5,
  Double = 6,
  Numeric = 7,
  Date = 8,
  Timestamp = 9,
  Binary = 10,
  Json = 11,
  Uuid = 12,
  Null = 13,
}

export type Value = null | number | bigint | boolean | string | Buffer;

export interface ColumnSchema {
  name: string;
  columnType: ColumnType;
  nullable: boolean;
}

export interface Row {
  values: Value[];
}

export class ResultSet {
  constructor(
    public readonly columns: ColumnSchema[],
    public readonly rows: Row[],
    public readonly affectedRows: bigint,
  ) {}

  first(): Row | undefined {
    return this.rows[0];
  }
}
