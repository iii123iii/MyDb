export var ColumnType;
(function (ColumnType) {
    ColumnType[ColumnType["Integer"] = 0] = "Integer";
    ColumnType[ColumnType["BigInt"] = 1] = "BigInt";
    ColumnType[ColumnType["Boolean"] = 2] = "Boolean";
    ColumnType[ColumnType["Text"] = 3] = "Text";
    ColumnType[ColumnType["SmallInt"] = 4] = "SmallInt";
    ColumnType[ColumnType["Real"] = 5] = "Real";
    ColumnType[ColumnType["Double"] = 6] = "Double";
    ColumnType[ColumnType["Numeric"] = 7] = "Numeric";
    ColumnType[ColumnType["Date"] = 8] = "Date";
    ColumnType[ColumnType["Timestamp"] = 9] = "Timestamp";
    ColumnType[ColumnType["Binary"] = 10] = "Binary";
    ColumnType[ColumnType["Json"] = 11] = "Json";
    ColumnType[ColumnType["Uuid"] = 12] = "Uuid";
    ColumnType[ColumnType["Null"] = 13] = "Null";
})(ColumnType || (ColumnType = {}));
export class ResultSet {
    columns;
    rows;
    affectedRows;
    constructor(columns, rows, affectedRows) {
        this.columns = columns;
        this.rows = rows;
        this.affectedRows = affectedRows;
    }
    first() {
        return this.rows[0];
    }
}
