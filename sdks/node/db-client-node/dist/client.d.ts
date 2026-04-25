import { type Socket } from "node:net";
import { type TLSSocket } from "node:tls";
import { ResultSet, type Value } from "./types.js";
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
export declare class Client {
    private readonly stream;
    private sessionId;
    private readonly reader;
    private constructor();
    static connect(addr: string, options: ConnectOptions): Promise<Client>;
    close(): Promise<void>;
    ping(payload: string): Promise<string>;
    executeSql(sql: string): Promise<ResultSet>;
    executeSqlBatch(sql: string): Promise<ResultSet[]>;
    prepare(sql: string): Promise<bigint>;
    executePrepared(statementId: bigint, params: Value[]): Promise<ResultSet>;
    closePrepared(statementId: bigint): Promise<void>;
    private handshake;
    private readResultSet;
    private readResultSetAfterMeta;
    private expectRequestId;
}
export type ClientSocket = Socket | TLSSocket;
//# sourceMappingURL=client.d.ts.map