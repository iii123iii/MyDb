import { readFileSync } from "node:fs";
import { once } from "node:events";
import { connect as connectTcp, type Socket } from "node:net";
import { connect as connectTls, type TLSSocket } from "node:tls";
import type { Duplex } from "node:stream";

import {
  FrameReader,
  MessageType,
  decodeAuthResponse,
  decodeAuthResult,
  decodeError,
  decodeResultBatchComplete,
  decodeResultChunk,
  decodeResultComplete,
  decodeResultMeta,
  decodePrepareSqlResult,
  decodeServerHello,
  encodeAuthRequest,
  encodeClosePrepared,
  encodeClientHello,
  encodeExecutePrepared,
  encodeExecuteSql,
  encodePrepareSql,
  nextIdentifier,
  writeFrame,
  type Frame,
} from "./protocol.js";
import { ResultSet, type Row, type Value } from "./types.js";

export interface TlsConfig {
  caCertPath: string;
  serverName?: string;
}

export interface ConnectOptions {
  username: string;
  password: string;
  tls?: TlsConfig;
  timeoutMs?: number;
}

export class Client {
  private readonly reader: FrameReader;

  private constructor(
    private readonly stream: Duplex,
    private sessionId: Buffer,
  ) {
    this.reader = new FrameReader(stream);
  }

  static async connect(addr: string, options: ConnectOptions): Promise<Client> {
    const { host, port } = splitAddr(addr);
    const stream = options.tls
      ? connectTls({
          host,
          port,
          ca: readFileSync(options.tls.caCertPath),
          servername: options.tls.serverName ?? host,
        })
      : connectTcp({ host, port });

    if (options.timeoutMs !== undefined) {
      stream.setTimeout(options.timeoutMs, () => {
        stream.destroy(new Error("connection timed out"));
      });
    }

    await waitForReady(stream, options.tls ? "secureConnect" : "connect");
    const client = new Client(stream, Buffer.alloc(16));
    return client.handshake(options.username, options.password);
  }

  async close(): Promise<void> {
    if (this.stream.destroyed) {
      return;
    }
    await new Promise<void>((resolve, reject) => {
      this.stream.once("error", reject);
      this.stream.end(() => {
        this.stream.off("error", reject);
        resolve();
      });
    });
  }

  async ping(payload: string): Promise<string> {
    const requestId = nextIdentifier();
    await writeFrame(
      this.stream,
      { messageType: MessageType.Ping, flags: 0, requestId, sessionId: this.sessionId },
      encodeExecuteSql(payload),
    );

    const { header, body } = await this.reader.readFrame();
    this.expectRequestId(header.requestId, requestId, "unexpected ping response id");
    if (header.messageType === MessageType.Error) {
      throw new Error(decodeError(body));
    }
    if (header.messageType !== MessageType.Pong) {
      throw new Error("expected pong");
    }
    return body.subarray(4).toString("utf8");
  }

  async executeSql(sql: string): Promise<ResultSet> {
    const requestId = nextIdentifier();
    await writeFrame(
      this.stream,
      { messageType: MessageType.ExecuteSql, flags: 0, requestId, sessionId: this.sessionId },
      encodeExecuteSql(sql),
    );
    return this.readResultSet(requestId);
  }

  async executeSqlBatch(sql: string): Promise<ResultSet[]> {
    const requestId = nextIdentifier();
    await writeFrame(
      this.stream,
      { messageType: MessageType.ExecuteSqlBatch, flags: 0, requestId, sessionId: this.sessionId },
      encodeExecuteSql(sql),
    );

    const results: ResultSet[] = [];
    while (true) {
      const frame = await this.reader.readFrame();
      this.expectRequestId(frame.header.requestId, requestId, "unexpected batch response request id");
      if (frame.header.messageType === MessageType.Error) {
        throw new Error(decodeError(frame.body));
      }
      if (frame.header.messageType === MessageType.ResultBatchComplete) {
        const resultCount = decodeResultBatchComplete(frame.body);
        if (resultCount !== results.length) {
          throw new Error("batch result count mismatch");
        }
        return results;
      }
      if (frame.header.messageType !== MessageType.ResultMeta) {
        throw new Error("expected batch result metadata");
      }
      results.push(await this.readResultSetAfterMeta(requestId, frame));
    }
  }

  async prepare(sql: string): Promise<bigint> {
    const requestId = nextIdentifier();
    await writeFrame(
      this.stream,
      { messageType: MessageType.PrepareSql, flags: 0, requestId, sessionId: this.sessionId },
      encodePrepareSql(sql),
    );
    const { header, body } = await this.reader.readFrame();
    this.expectRequestId(header.requestId, requestId, "unexpected prepare response request id");
    if (header.messageType === MessageType.Error) {
      throw new Error(decodeError(body));
    }
    if (header.messageType !== MessageType.PrepareSqlResult) {
      throw new Error("expected prepare result");
    }
    return decodePrepareSqlResult(body);
  }

  async executePrepared(statementId: bigint, params: Value[]): Promise<ResultSet> {
    const requestId = nextIdentifier();
    await writeFrame(
      this.stream,
      { messageType: MessageType.ExecutePrepared, flags: 0, requestId, sessionId: this.sessionId },
      encodeExecutePrepared(statementId, params),
    );
    return this.readResultSet(requestId);
  }

  async closePrepared(statementId: bigint): Promise<void> {
    const requestId = nextIdentifier();
    await writeFrame(
      this.stream,
      { messageType: MessageType.ClosePrepared, flags: 0, requestId, sessionId: this.sessionId },
      encodeClosePrepared(statementId),
    );
    await this.readResultSet(requestId);
  }

  private async handshake(username: string, password: string): Promise<Client> {
    const helloRequestId = nextIdentifier();
    await writeFrame(
      this.stream,
      {
        messageType: MessageType.ClientHello,
        flags: 0,
        requestId: helloRequestId,
        sessionId: Buffer.alloc(16),
      },
      encodeClientHello("db-client-node"),
    );

    const hello = await this.reader.readFrame();
    this.expectRequestId(hello.header.requestId, helloRequestId, "expected server hello");
    if (hello.header.messageType !== MessageType.ServerHello) {
      throw new Error("expected server hello");
    }
    const { sessionId } = decodeServerHello(hello.body);

    this.sessionId = sessionId;
    const authRequestId = nextIdentifier();
    await writeFrame(
      this.stream,
      {
        messageType: MessageType.AuthRequest,
        flags: 0,
        requestId: authRequestId,
        sessionId,
      },
      encodeAuthRequest(username, password),
    );

    const authResponse = await this.reader.readFrame();
    this.expectRequestId(authResponse.header.requestId, authRequestId, "expected auth response");
    if (authResponse.header.messageType !== MessageType.AuthResponse) {
      throw new Error("expected auth response");
    }
    const accepted = decodeAuthResponse(authResponse.body);
    if (!accepted.accepted) {
      throw new Error(accepted.message);
    }

    const authResult = await this.reader.readFrame();
    this.expectRequestId(authResult.header.requestId, authRequestId, "expected auth result");
    if (authResult.header.messageType !== MessageType.AuthResult) {
      throw new Error("expected auth result");
    }
    const ready = decodeAuthResult(authResult.body);
    if (!ready.ready) {
      throw new Error(ready.message);
    }
    return this;
  }

  private async readResultSet(requestId: Buffer): Promise<ResultSet> {
    const meta = await this.reader.readFrame();
    this.expectRequestId(meta.header.requestId, requestId, "unexpected result metadata request id");
    if (meta.header.messageType === MessageType.Error) {
      throw new Error(decodeError(meta.body));
    }
    if (meta.header.messageType !== MessageType.ResultMeta) {
      throw new Error("expected result metadata");
    }
    return this.readResultSetAfterMeta(requestId, meta);
  }

  private async readResultSetAfterMeta(requestId: Buffer, meta: Frame): Promise<ResultSet> {
    const columns = decodeResultMeta(meta.body);
    const rows: Row[] = [];

    while (true) {
      const frame = await this.reader.readFrame();
      this.expectRequestId(frame.header.requestId, requestId, "unexpected result frame request id");
      if (frame.header.messageType === MessageType.Error) {
        throw new Error(decodeError(frame.body));
      }
      if (frame.header.messageType === MessageType.ResultChunk) {
        rows.push(...decodeResultChunk(frame.body));
        continue;
      }
      if (frame.header.messageType === MessageType.ResultComplete) {
        return new ResultSet(columns, rows, decodeResultComplete(frame.body));
      }
      throw new Error("expected result chunk or complete");
    }
  }

  private expectRequestId(actual: Buffer, expected: Buffer, message: string): void {
    if (!actual.equals(expected)) {
      throw new Error(message);
    }
  }
}

function splitAddr(addr: string): { host: string; port: number } {
  const index = addr.lastIndexOf(":");
  if (index < 0) {
    throw new Error("address must be in host:port form");
  }
  return {
    host: addr.slice(0, index).replace(/^\[(.*)]$/, "$1"),
    port: Number.parseInt(addr.slice(index + 1), 10),
  };
}

export type ClientSocket = Socket | TLSSocket;

async function waitForReady(stream: Duplex, eventName: "connect" | "secureConnect"): Promise<void> {
  if ("connecting" in stream && stream.connecting === false && eventName === "connect") {
    return;
  }

  const error = once(stream, "error").then(([cause]) => {
    throw cause;
  });
  await Promise.race([once(stream, eventName), error]);
}
