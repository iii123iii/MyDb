import { randomUUID } from "node:crypto";
const MAGIC = Buffer.from("DBX1", "ascii");
const VERSION_MAJOR = 2;
const VERSION_MINOR = 0;
const HEADER_LENGTH = 60;
export var MessageType;
(function (MessageType) {
    MessageType[MessageType["ClientHello"] = 1] = "ClientHello";
    MessageType[MessageType["ServerHello"] = 2] = "ServerHello";
    MessageType[MessageType["AuthRequest"] = 3] = "AuthRequest";
    MessageType[MessageType["AuthResponse"] = 4] = "AuthResponse";
    MessageType[MessageType["AuthResult"] = 5] = "AuthResult";
    MessageType[MessageType["Ping"] = 6] = "Ping";
    MessageType[MessageType["Pong"] = 7] = "Pong";
    MessageType[MessageType["ExecuteSql"] = 8] = "ExecuteSql";
    MessageType[MessageType["ResultMeta"] = 9] = "ResultMeta";
    MessageType[MessageType["ResultChunk"] = 10] = "ResultChunk";
    MessageType[MessageType["ResultComplete"] = 11] = "ResultComplete";
    MessageType[MessageType["Error"] = 12] = "Error";
    MessageType[MessageType["ExecuteSqlBatch"] = 20] = "ExecuteSqlBatch";
    MessageType[MessageType["ResultBatchComplete"] = 21] = "ResultBatchComplete";
    MessageType[MessageType["PrepareSql"] = 22] = "PrepareSql";
    MessageType[MessageType["PrepareSqlResult"] = 23] = "PrepareSqlResult";
    MessageType[MessageType["ExecutePrepared"] = 24] = "ExecutePrepared";
    MessageType[MessageType["ClosePrepared"] = 25] = "ClosePrepared";
})(MessageType || (MessageType = {}));
export function nextIdentifier() {
    return Buffer.from(randomUUID().replaceAll("-", ""), "hex");
}
export function encodeClientHello(clientName) {
    return Buffer.concat([
        encodeString(clientName),
        encodeU16(VERSION_MAJOR),
        encodeU16(VERSION_MINOR),
    ]);
}
export function encodeAuthRequest(username, password) {
    return Buffer.concat([encodeString(username), encodeString(password)]);
}
export function encodeExecuteSql(sql) {
    return encodeString(sql);
}
export function encodePrepareSql(sql) {
    return Buffer.concat([Buffer.from([0]), encodeString(sql)]);
}
export function encodeExecutePrepared(statementId, params) {
    const id = Buffer.allocUnsafe(8);
    id.writeBigUInt64BE(statementId, 0);
    return Buffer.concat([id, encodeRow(params)]);
}
export function encodeClosePrepared(statementId) {
    const id = Buffer.allocUnsafe(8);
    id.writeBigUInt64BE(statementId, 0);
    return id;
}
export function decodePrepareSqlResult(body) {
    return body.readBigUInt64BE(0);
}
export function writeFrame(stream, header, body) {
    const frame = Buffer.allocUnsafe(HEADER_LENGTH + body.length);
    MAGIC.copy(frame, 0);
    frame.writeUInt16BE(VERSION_MAJOR, 4);
    frame.writeUInt16BE(VERSION_MINOR, 6);
    frame.writeUInt16BE(header.messageType, 8);
    frame.writeUInt16BE(header.flags, 10);
    frame.writeUInt32BE(HEADER_LENGTH, 12);
    frame.writeBigUInt64BE(BigInt(body.length), 16);
    header.requestId.copy(frame, 24);
    header.sessionId.copy(frame, 40);
    frame.writeUInt32BE(checksum(body), 56);
    body.copy(frame, HEADER_LENGTH);
    return new Promise((resolve, reject) => {
        stream.write(frame, (error) => {
            if (error) {
                reject(error);
            }
            else {
                resolve();
            }
        });
    });
}
export class FrameReader {
    stream;
    buffered = Buffer.alloc(0);
    ended = false;
    error;
    waiting = [];
    constructor(stream) {
        this.stream = stream;
        stream.on("data", (chunk) => {
            this.buffered = Buffer.concat([this.buffered, chunk]);
            this.wake();
        });
        stream.on("end", () => {
            this.ended = true;
            this.wake();
        });
        stream.on("close", () => {
            this.ended = true;
            this.wake();
        });
        stream.on("error", (error) => {
            this.error = error;
            this.wake();
        });
    }
    async readFrame() {
        const headerBytes = await this.readExact(HEADER_LENGTH);
        if (!headerBytes.subarray(0, 4).equals(MAGIC)) {
            throw new Error("invalid protocol magic");
        }
        const versionMajor = headerBytes.readUInt16BE(4);
        const versionMinor = headerBytes.readUInt16BE(6);
        if (versionMajor !== VERSION_MAJOR || versionMinor !== VERSION_MINOR) {
            throw new Error(`unsupported protocol version ${versionMajor}.${versionMinor}`);
        }
        const headerLength = headerBytes.readUInt32BE(12);
        if (headerLength !== HEADER_LENGTH) {
            throw new Error("unexpected header length");
        }
        const bodyLength = Number(headerBytes.readBigUInt64BE(16));
        if (!Number.isSafeInteger(bodyLength)) {
            throw new Error("frame body is too large");
        }
        const body = await this.readExact(bodyLength);
        const expectedChecksum = headerBytes.readUInt32BE(56);
        if (checksum(body) !== expectedChecksum) {
            throw new Error("frame checksum mismatch");
        }
        return {
            header: {
                messageType: headerBytes.readUInt16BE(8),
                flags: headerBytes.readUInt16BE(10),
                requestId: headerBytes.subarray(24, 40),
                sessionId: headerBytes.subarray(40, 56),
            },
            body,
        };
    }
    async readExact(length) {
        while (this.buffered.length < length) {
            if (this.error) {
                throw this.error;
            }
            if (this.ended) {
                throw new Error("early eof");
            }
            await new Promise((resolve) => this.waiting.push(resolve));
        }
        const chunk = this.buffered.subarray(0, length);
        this.buffered = this.buffered.subarray(length);
        return chunk;
    }
    wake() {
        for (const resolve of this.waiting.splice(0)) {
            resolve();
        }
    }
}
export function decodeServerHello(body) {
    const [serverName, offset] = decodeString(body, 0);
    return { serverName, sessionId: body.subarray(offset + 4, offset + 20) };
}
export function decodeAuthResponse(body) {
    const [message] = decodeString(body, 1);
    return { accepted: body[0] === 1, message };
}
export function decodeAuthResult(body) {
    const [message] = decodeString(body, 1);
    return { ready: body[0] === 1, message };
}
export function decodeError(body) {
    const [message] = decodeString(body, 5);
    return message;
}
export function decodeResultMeta(body) {
    let offset = 0;
    const count = body.readUInt32BE(offset);
    offset += 4;
    const columns = [];
    for (let index = 0; index < count; index += 1) {
        const [name, nameOffset] = decodeString(body, offset);
        offset = nameOffset;
        const columnType = body[offset];
        offset += 1;
        const nullable = body[offset] === 1;
        offset += 1;
        columns.push({ name, columnType, nullable });
    }
    return columns;
}
export function decodeResultChunk(body) {
    let offset = 0;
    const rowCount = body.readUInt32BE(offset);
    offset += 4;
    const rows = [];
    for (let rowIndex = 0; rowIndex < rowCount; rowIndex += 1) {
        const valueCount = body.readUInt32BE(offset);
        offset += 4;
        const values = [];
        for (let valueIndex = 0; valueIndex < valueCount; valueIndex += 1) {
            const tag = body[offset];
            offset += 1;
            switch (tag) {
                case 0:
                    values.push(null);
                    break;
                case 1:
                    values.push(body.readInt32BE(offset));
                    offset += 4;
                    break;
                case 2:
                    values.push(body.readBigInt64BE(offset));
                    offset += 8;
                    break;
                case 3:
                    values.push(body[offset] === 1);
                    offset += 1;
                    break;
                case 4:
                case 8:
                case 9:
                case 10:
                case 12:
                case 13: {
                    const [text, textOffset] = decodeString(body, offset);
                    values.push(text);
                    offset = textOffset;
                    break;
                }
                case 5:
                    values.push(body.readInt16BE(offset));
                    offset += 2;
                    break;
                case 6:
                    values.push(body.readFloatBE(offset));
                    offset += 4;
                    break;
                case 7:
                    values.push(body.readDoubleBE(offset));
                    offset += 8;
                    break;
                case 11: {
                    const length = body.readUInt32BE(offset);
                    offset += 4;
                    values.push(body.subarray(offset, offset + length));
                    offset += length;
                    break;
                }
                default:
                    throw new Error(`unknown value tag ${tag}`);
            }
        }
        rows.push({ values });
    }
    return rows;
}
export function decodeResultComplete(body) {
    return body.readBigUInt64BE(0);
}
export function decodeResultBatchComplete(body) {
    return body.readUInt32BE(0);
}
function encodeRow(values) {
    const count = Buffer.allocUnsafe(4);
    count.writeUInt32BE(values.length, 0);
    const parts = [count];
    for (const value of values) {
        if (value === null) {
            parts.push(Buffer.from([0]));
        }
        else if (typeof value === "boolean") {
            parts.push(Buffer.from([3, value ? 1 : 0]));
        }
        else if (typeof value === "bigint") {
            const buffer = Buffer.allocUnsafe(9);
            buffer[0] = 2;
            buffer.writeBigInt64BE(value, 1);
            parts.push(buffer);
        }
        else if (typeof value === "number") {
            const buffer = Buffer.allocUnsafe(5);
            buffer[0] = 1;
            buffer.writeInt32BE(value, 1);
            parts.push(buffer);
        }
        else if (Buffer.isBuffer(value)) {
            const length = Buffer.allocUnsafe(5);
            length[0] = 11;
            length.writeUInt32BE(value.length, 1);
            parts.push(length, value);
        }
        else {
            parts.push(Buffer.from([4]), encodeString(value));
        }
    }
    return Buffer.concat(parts);
}
function encodeString(value) {
    const raw = Buffer.from(value, "utf8");
    const length = Buffer.allocUnsafe(4);
    length.writeUInt32BE(raw.length, 0);
    return Buffer.concat([length, raw]);
}
function encodeU16(value) {
    const buffer = Buffer.allocUnsafe(2);
    buffer.writeUInt16BE(value, 0);
    return buffer;
}
function decodeString(buffer, offset) {
    const length = buffer.readUInt32BE(offset);
    const start = offset + 4;
    const end = start + length;
    return [buffer.toString("utf8", start, end), end];
}
function checksum(data) {
    let value = 0;
    for (const byte of data) {
        value = Math.imul(value, 16777619) ^ byte;
        value >>>= 0;
    }
    return value;
}
