use db_common::Result;
use db_protocol::{ErrorResponse, FrameHeader, ProtocolMessage};
use db_protocol_codec::write_frame;
use tokio::io::{AsyncRead, AsyncWrite};

pub(crate) async fn write_protocol_error(
    stream: &mut impl AsyncWriteExtCompat,
    session_id: [u8; 16],
    request_id: [u8; 16],
    message: &str,
) -> Result<()> {
    write_message(
        stream,
        request_id,
        session_id,
        ProtocolMessage::Error(ErrorResponse {
            code: 1,
            retryable: false,
            message: message.to_string(),
        }),
    )
    .await
}

pub(crate) async fn write_message(
    stream: &mut impl AsyncWriteExtCompat,
    request_id: [u8; 16],
    session_id: [u8; 16],
    message: ProtocolMessage,
) -> Result<()> {
    let header =
        FrameHeader { message_type: message.message_type(), flags: 0, request_id, session_id };
    write_frame(stream, &header, &message).await
}

pub(crate) trait AsyncWriteExtCompat: AsyncRead + AsyncWrite + Unpin {}

impl<T> AsyncWriteExtCompat for T where T: AsyncRead + AsyncWrite + Unpin {}
