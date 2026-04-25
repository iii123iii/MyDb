from __future__ import annotations

import socket
import ssl
from dataclasses import dataclass
from typing import BinaryIO

from .protocol import (
    FrameHeader,
    MessageType,
    decode_auth_response,
    decode_auth_result,
    decode_error,
    decode_result_chunk,
    decode_result_batch_complete,
    decode_result_complete,
    decode_result_meta,
    decode_prepare_sql_result,
    decode_server_hello,
    encode_auth_request,
    encode_close_prepared,
    encode_client_hello,
    encode_execute_prepared,
    encode_execute_sql,
    encode_prepare_sql,
    next_identifier,
    read_frame,
    write_frame,
)
from .types import ResultSet, Value


@dataclass(slots=True)
class TlsConfig:
    ca_cert_path: str
    server_name: str | None = None


class Client:
    def __init__(
        self,
        stream: socket.socket | BinaryIO,
        session_id: bytes,
        sock: socket.socket | None = None,
    ) -> None:
        if sock is None and isinstance(stream, socket.socket):
            self._socket: socket.socket | None = stream
            self._stream = stream.makefile("rwb")
        else:
            self._socket = sock
            self._stream = stream
        self._session_id = session_id

    @classmethod
    def connect(
        cls,
        addr: str,
        *,
        username: str,
        password: str,
        tls: TlsConfig | None = None,
        timeout: float = 5.0,
    ) -> "Client":
        host, port = _split_addr(addr)
        raw = socket.create_connection((host, port), timeout=timeout)
        if tls is not None:
            context = ssl.create_default_context(cafile=tls.ca_cert_path)
            raw = context.wrap_socket(raw, server_hostname=tls.server_name or host)

        stream = raw.makefile("rwb")
        hello_request_id = next_identifier()
        write_frame(
            stream,
            FrameHeader(MessageType.CLIENT_HELLO, 0, hello_request_id, bytes(16)),
            encode_client_hello("db-client-python"),
        )
        header, body = read_frame(stream)
        if header.request_id != hello_request_id or header.message_type != MessageType.SERVER_HELLO:
            raise ValueError("expected server hello")
        _, session_id = decode_server_hello(body)

        auth_request_id = next_identifier()
        write_frame(
            stream,
            FrameHeader(MessageType.AUTH_REQUEST, 0, auth_request_id, session_id),
            encode_auth_request(username, password),
        )
        header, body = read_frame(stream)
        if header.request_id != auth_request_id or header.message_type != MessageType.AUTH_RESPONSE:
            raise ValueError("expected auth response")
        accepted, message = decode_auth_response(body)
        if not accepted:
            raise ValueError(message)
        header, body = read_frame(stream)
        if header.request_id != auth_request_id or header.message_type != MessageType.AUTH_RESULT:
            raise ValueError("expected auth result")
        ready, message = decode_auth_result(body)
        if not ready:
            raise ValueError(message)
        return cls(stream, session_id, raw)

    def close(self) -> None:
        self._stream.close()
        if self._socket is not None:
            self._socket.close()

    def ping(self, payload: str) -> str:
        request_id = next_identifier()
        write_frame(
            self._stream,
            FrameHeader(MessageType.PING, 0, request_id, self._session_id),
            encode_execute_sql(payload),
        )
        header, body = read_frame(self._stream)
        if header.request_id != request_id:
            raise ValueError("unexpected ping response id")
        if header.message_type == MessageType.ERROR:
            raise ValueError(decode_error(body))
        if header.message_type != MessageType.PONG:
            raise ValueError("expected pong")
        return body[4:].decode("utf-8")

    def execute_sql(self, sql: str) -> ResultSet:
        request_id = next_identifier()
        write_frame(
            self._stream,
            FrameHeader(MessageType.EXECUTE_SQL, 0, request_id, self._session_id),
            encode_execute_sql(sql),
        )

        return self._read_result_set(request_id)

    def execute_sql_batch(self, sql: str) -> list[ResultSet]:
        request_id = next_identifier()
        write_frame(
            self._stream,
            FrameHeader(MessageType.EXECUTE_SQL_BATCH, 0, request_id, self._session_id),
            encode_execute_sql(sql),
        )

        results: list[ResultSet] = []
        while True:
            header, body = read_frame(self._stream)
            if header.request_id != request_id:
                raise ValueError("unexpected batch response request id")
            if header.message_type == MessageType.ERROR:
                raise ValueError(decode_error(body))
            if header.message_type == MessageType.RESULT_BATCH_COMPLETE:
                result_count = decode_result_batch_complete(body)
                if result_count != len(results):
                    raise ValueError("batch result count mismatch")
                return results
            if header.message_type != MessageType.RESULT_META:
                raise ValueError("expected batch result metadata")
            results.append(self._read_result_set_after_meta(request_id, body))

    def prepare(self, sql: str) -> int:
        request_id = next_identifier()
        write_frame(
            self._stream,
            FrameHeader(MessageType.PREPARE_SQL, 0, request_id, self._session_id),
            encode_prepare_sql(sql),
        )
        header, body = read_frame(self._stream)
        if header.request_id != request_id:
            raise ValueError("unexpected prepare response request id")
        if header.message_type == MessageType.ERROR:
            raise ValueError(decode_error(body))
        if header.message_type != MessageType.PREPARE_SQL_RESULT:
            raise ValueError("expected prepare result")
        return decode_prepare_sql_result(body)

    def execute_prepared(self, statement_id: int, params: list[Value]) -> ResultSet:
        request_id = next_identifier()
        write_frame(
            self._stream,
            FrameHeader(MessageType.EXECUTE_PREPARED, 0, request_id, self._session_id),
            encode_execute_prepared(statement_id, params),
        )
        return self._read_result_set(request_id)

    def close_prepared(self, statement_id: int) -> None:
        request_id = next_identifier()
        write_frame(
            self._stream,
            FrameHeader(MessageType.CLOSE_PREPARED, 0, request_id, self._session_id),
            encode_close_prepared(statement_id),
        )
        self._read_result_set(request_id)

    def _read_result_set(self, request_id: bytes) -> ResultSet:
        meta_header, meta_body = read_frame(self._stream)
        if meta_header.request_id != request_id:
            raise ValueError("unexpected result metadata request id")
        if meta_header.message_type == MessageType.ERROR:
            raise ValueError(decode_error(meta_body))
        return self._read_result_set_after_meta(request_id, meta_body)

    def _read_result_set_after_meta(self, request_id: bytes, meta_body: bytes) -> ResultSet:
        columns = decode_result_meta(meta_body)
        rows = []
        while True:
            header, body = read_frame(self._stream)
            if header.request_id != request_id:
                raise ValueError("unexpected result frame request id")
            if header.message_type == MessageType.ERROR:
                raise ValueError(decode_error(body))
            if header.message_type == MessageType.RESULT_CHUNK:
                rows.extend(decode_result_chunk(body))
                continue
            if header.message_type == MessageType.RESULT_COMPLETE:
                return ResultSet(
                    columns=columns,
                    rows=rows,
                    affected_rows=decode_result_complete(body),
                )
            raise ValueError("expected result chunk or complete")


def _split_addr(addr: str) -> tuple[str, int]:
    host, port = addr.rsplit(":", 1)
    return host.strip("[]"), int(port)
