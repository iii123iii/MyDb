from __future__ import annotations

import struct
import uuid
from dataclasses import dataclass
from enum import IntEnum
from typing import BinaryIO

from .types import ColumnSchema, ColumnType, Row, Value


MAGIC = b"DBX1"
VERSION_MAJOR = 2
VERSION_MINOR = 0
HEADER_LENGTH = 60


class MessageType(IntEnum):
    CLIENT_HELLO = 1
    SERVER_HELLO = 2
    AUTH_REQUEST = 3
    AUTH_RESPONSE = 4
    AUTH_RESULT = 5
    PING = 6
    PONG = 7
    EXECUTE_SQL = 8
    RESULT_META = 9
    RESULT_CHUNK = 10
    RESULT_COMPLETE = 11
    ERROR = 12
    EXECUTE_SQL_BATCH = 20
    RESULT_BATCH_COMPLETE = 21
    PREPARE_SQL = 22
    PREPARE_SQL_RESULT = 23
    EXECUTE_PREPARED = 24
    CLOSE_PREPARED = 25


@dataclass(slots=True)
class FrameHeader:
    message_type: MessageType
    flags: int
    request_id: bytes
    session_id: bytes


def next_identifier() -> bytes:
    return uuid.uuid4().bytes


def checksum(data: bytes) -> int:
    value = 0
    for byte in data:
        value = ((value * 16777619) ^ byte) & 0xFFFFFFFF
    return value


def write_frame(stream: BinaryIO, header: FrameHeader, body: bytes) -> None:
    frame = bytearray()
    frame.extend(MAGIC)
    frame.extend(struct.pack(">HHHHIQ", VERSION_MAJOR, VERSION_MINOR, int(header.message_type), header.flags, HEADER_LENGTH, len(body)))
    frame.extend(header.request_id)
    frame.extend(header.session_id)
    frame.extend(struct.pack(">I", checksum(body)))
    frame.extend(body)
    stream.write(frame)
    stream.flush()


def read_frame(stream: BinaryIO) -> tuple[FrameHeader, bytes]:
    header_bytes = read_exact(stream, HEADER_LENGTH)
    if header_bytes[:4] != MAGIC:
        raise ValueError("invalid protocol magic")
    version_major, version_minor, message_type, flags, header_length, body_length = struct.unpack(
        ">HHHHIQ", header_bytes[4:24]
    )
    if (version_major, version_minor) != (VERSION_MAJOR, VERSION_MINOR):
        raise ValueError(f"unsupported protocol version {version_major}.{version_minor}")
    if header_length != HEADER_LENGTH:
        raise ValueError("unexpected header length")
    request_id = header_bytes[24:40]
    session_id = header_bytes[40:56]
    expected_checksum = struct.unpack(">I", header_bytes[56:60])[0]
    body = read_exact(stream, body_length)
    if checksum(body) != expected_checksum:
        raise ValueError("frame checksum mismatch")
    return FrameHeader(MessageType(message_type), flags, request_id, session_id), body


def encode_string(value: str) -> bytes:
    raw = value.encode("utf-8")
    return struct.pack(">I", len(raw)) + raw


def decode_string(buffer: memoryview, offset: int) -> tuple[str, int]:
    length = struct.unpack(">I", buffer[offset : offset + 4])[0]
    offset += 4
    data = bytes(buffer[offset : offset + length])
    return data.decode("utf-8"), offset + length


def encode_client_hello(client_name: str) -> bytes:
    return encode_string(client_name) + struct.pack(">HH", VERSION_MAJOR, VERSION_MINOR)


def encode_auth_request(username: str, password: str) -> bytes:
    return encode_string(username) + encode_string(password)


def encode_execute_sql(sql: str) -> bytes:
    return encode_string(sql)


def encode_prepare_sql(sql: str) -> bytes:
    return b"\x00" + encode_string(sql)


def encode_execute_prepared(statement_id: int, params: list[Value]) -> bytes:
    return struct.pack(">Q", statement_id) + encode_row(params)


def encode_close_prepared(statement_id: int) -> bytes:
    return struct.pack(">Q", statement_id)


def decode_prepare_sql_result(body: bytes) -> int:
    return struct.unpack(">Q", body[:8])[0]


def decode_auth_response(body: bytes) -> tuple[bool, str]:
    accepted = body[0] == 1
    message, _ = decode_string(memoryview(body), 1)
    return accepted, message


def decode_auth_result(body: bytes) -> tuple[bool, str]:
    ready = body[0] == 1
    message, _ = decode_string(memoryview(body), 1)
    return ready, message


def decode_server_hello(body: bytes) -> tuple[str, bytes]:
    name, offset = decode_string(memoryview(body), 0)
    offset += 4
    return name, body[offset : offset + 16]


def decode_error(body: bytes) -> str:
    offset = 4 + 1
    message, _ = decode_string(memoryview(body), offset)
    return message


def decode_result_meta(body: bytes) -> list[ColumnSchema]:
    buffer = memoryview(body)
    offset = 0
    count = struct.unpack(">I", buffer[offset : offset + 4])[0]
    offset += 4
    columns: list[ColumnSchema] = []
    for _ in range(count):
        name, offset = decode_string(buffer, offset)
        column_type = ColumnType(buffer[offset])
        offset += 1
        nullable = buffer[offset] == 1
        offset += 1
        columns.append(ColumnSchema(name=name, column_type=column_type, nullable=nullable))
    return columns


def decode_result_chunk(body: bytes) -> list[Row]:
    buffer = memoryview(body)
    offset = 0
    count = struct.unpack(">I", buffer[offset : offset + 4])[0]
    offset += 4
    rows: list[Row] = []
    for _ in range(count):
        value_count = struct.unpack(">I", buffer[offset : offset + 4])[0]
        offset += 4
        values: list[Value] = []
        for _ in range(value_count):
            tag = buffer[offset]
            offset += 1
            if tag == 0:
                values.append(None)
            elif tag == 1:
                values.append(struct.unpack(">i", buffer[offset : offset + 4])[0])
                offset += 4
            elif tag == 2:
                values.append(struct.unpack(">q", buffer[offset : offset + 8])[0])
                offset += 8
            elif tag == 3:
                values.append(buffer[offset] == 1)
                offset += 1
            elif tag == 4:
                text, offset = decode_string(buffer, offset)
                values.append(text)
            elif tag == 5:
                values.append(struct.unpack(">h", buffer[offset : offset + 2])[0])
                offset += 2
            elif tag == 6:
                values.append(struct.unpack(">f", buffer[offset : offset + 4])[0])
                offset += 4
            elif tag == 7:
                values.append(struct.unpack(">d", buffer[offset : offset + 8])[0])
                offset += 8
            elif tag in (8, 9, 10, 12, 13):
                text, offset = decode_string(buffer, offset)
                values.append(text)
            elif tag == 11:
                length = struct.unpack(">I", buffer[offset : offset + 4])[0]
                offset += 4
                values.append(bytes(buffer[offset : offset + length]))
                offset += length
            else:
                raise ValueError("unknown value tag")
        rows.append(Row(values))
    return rows


def decode_result_complete(body: bytes) -> int:
    return struct.unpack(">Q", body)[0]


def decode_result_batch_complete(body: bytes) -> int:
    return struct.unpack(">I", body)[0]


def encode_row(values: list[Value]) -> bytes:
    out = bytearray(struct.pack(">I", len(values)))
    for value in values:
        if value is None:
            out.append(0)
        elif isinstance(value, bool):
            out.append(3)
            out.append(1 if value else 0)
        elif isinstance(value, int):
            if -(2**31) <= value < 2**31:
                out.append(1)
                out.extend(struct.pack(">i", value))
            else:
                out.append(2)
                out.extend(struct.pack(">q", value))
        elif isinstance(value, bytes):
            out.append(11)
            out.extend(struct.pack(">I", len(value)))
            out.extend(value)
        else:
            out.append(4)
            out.extend(encode_string(str(value)))
    return bytes(out)


def read_exact(stream: BinaryIO, length: int) -> bytes:
    remaining = length
    chunks: list[bytes] = []
    while remaining > 0:
        chunk = stream.read(remaining)
        if not chunk:
            raise EOFError("early eof")
        chunks.append(chunk)
        remaining -= len(chunk)
    return b"".join(chunks)
