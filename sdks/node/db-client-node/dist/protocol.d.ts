import type { Duplex } from "node:stream";
import { type ColumnSchema, type Row, type Value } from "./types.js";
export declare enum MessageType {
    ClientHello = 1,
    ServerHello = 2,
    AuthRequest = 3,
    AuthResponse = 4,
    AuthResult = 5,
    Ping = 6,
    Pong = 7,
    ExecuteSql = 8,
    ResultMeta = 9,
    ResultChunk = 10,
    ResultComplete = 11,
    Error = 12,
    ExecuteSqlBatch = 20,
    ResultBatchComplete = 21,
    PrepareSql = 22,
    PrepareSqlResult = 23,
    ExecutePrepared = 24,
    ClosePrepared = 25
}
export interface FrameHeader {
    messageType: MessageType;
    flags: number;
    requestId: Buffer;
    sessionId: Buffer;
}
export interface Frame {
    header: FrameHeader;
    body: Buffer;
}
export declare function nextIdentifier(): Buffer;
export declare function encodeClientHello(clientName: string): Buffer;
export declare function encodeAuthRequest(username: string, password: string): Buffer;
export declare function encodeExecuteSql(sql: string): Buffer;
export declare function encodePrepareSql(sql: string): Buffer;
export declare function encodeExecutePrepared(statementId: bigint, params: Value[]): Buffer;
export declare function encodeClosePrepared(statementId: bigint): Buffer;
export declare function decodePrepareSqlResult(body: Buffer): bigint;
export declare function writeFrame(stream: Duplex, header: FrameHeader, body: Buffer): Promise<void>;
export declare class FrameReader {
    private readonly stream;
    private buffered;
    private ended;
    private error;
    private readonly waiting;
    constructor(stream: Duplex);
    readFrame(): Promise<Frame>;
    private readExact;
    private wake;
}
export declare function decodeServerHello(body: Buffer): {
    serverName: string;
    sessionId: Buffer;
};
export declare function decodeAuthResponse(body: Buffer): {
    accepted: boolean;
    message: string;
};
export declare function decodeAuthResult(body: Buffer): {
    ready: boolean;
    message: string;
};
export declare function decodeError(body: Buffer): string;
export declare function decodeResultMeta(body: Buffer): ColumnSchema[];
export declare function decodeResultChunk(body: Buffer): Row[];
export declare function decodeResultComplete(body: Buffer): bigint;
export declare function decodeResultBatchComplete(body: Buffer): number;
//# sourceMappingURL=protocol.d.ts.map