use db_common::{RequestId, SessionId};

use crate::MessageType;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameHeader {
    pub message_type: MessageType,
    pub flags: u16,
    pub request_id: RequestId,
    pub session_id: SessionId,
}
