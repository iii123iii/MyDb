from __future__ import annotations

from dataclasses import dataclass
from enum import Enum
from typing import Optional, Union


class ColumnType(Enum):
    INTEGER = 0
    BIGINT = 1
    BOOLEAN = 2
    TEXT = 3


Value = Union[None, int, bool, str]


@dataclass(slots=True)
class ColumnSchema:
    name: str
    column_type: ColumnType
    nullable: bool


@dataclass(slots=True)
class Row:
    values: list[Value]


@dataclass(slots=True)
class ResultSet:
    columns: list[ColumnSchema]
    rows: list[Row]
    affected_rows: int

    def first(self) -> Optional[Row]:
        return self.rows[0] if self.rows else None
