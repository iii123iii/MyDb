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
  decodeServerHello,
  encodeAuthRequest,
  encodeClientHello,
  encodeExecuteSql,
  nextIdentifier,
  writeFrame,
  type Frame,
} from "./protocol.js";
import { ResultSet } from "./types.js";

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

    const chunk = await this.reader.readFrame();
    this.expectRequestId(chunk.header.requestId, requestId, "unexpected result chunk request id");
    if (chunk.header.messageType === MessageType.Error) {
      throw new Error(decodeError(chunk.body));
    }
    if (chunk.header.messageType !== MessageType.ResultChunk) {
      throw new Error("expected result chunk");
    }
    const rows = decodeResultChunk(chunk.body);

    const complete = await this.reader.readFrame();
    this.expectRequestId(complete.header.requestId, requestId, "unexpected result complete request id");
    if (complete.header.messageType === MessageType.Error) {
      throw new Error(decodeError(complete.body));
    }
    if (complete.header.messageType !== MessageType.ResultComplete) {
      throw new Error("expected result complete");
    }
    return new ResultSet(columns, rows, decodeResultComplete(complete.body));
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
