//! Agent Gateway wire framing and enrollment token helpers (M7 multi-host foundation).
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

pub const FRAME_VERSION: u8 = 1;
pub const MAX_FRAME_PAYLOAD: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameType {
    Hello = 0x01,
    RpcRequest = 0x02,
    RpcResponse = 0x03,
    EventSubscribe = 0x04,
    Event = 0x05,
    StreamOpen = 0x06,
    StreamData = 0x07,
    StreamClose = 0x08,
    Cancel = 0x09,
    Ping = 0x0a,
    Pong = 0x0b,
    Error = 0x0c,
    FlowUpdate = 0x0d,
}

impl FrameType {
    pub fn from_u8(v: u8) -> Result<Self, GatewayError> {
        Ok(match v {
            0x01 => Self::Hello,
            0x02 => Self::RpcRequest,
            0x03 => Self::RpcResponse,
            0x04 => Self::EventSubscribe,
            0x05 => Self::Event,
            0x06 => Self::StreamOpen,
            0x07 => Self::StreamData,
            0x08 => Self::StreamClose,
            0x09 => Self::Cancel,
            0x0a => Self::Ping,
            0x0b => Self::Pong,
            0x0c => Self::Error,
            0x0d => Self::FlowUpdate,
            other => {
                return Err(GatewayError::InvalidFrame(format!(
                    "unknown frame type {other}"
                )));
            }
        })
    }
}

#[derive(Debug, Error)]
pub enum GatewayError {
    #[error("invalid frame: {0}")]
    InvalidFrame(String),
    #[error("frame payload too large: {0}")]
    TooLarge(usize),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    pub version: u8,
    pub kind: u8,
    pub flags: u16,
    pub stream_id: u32,
    pub payload: Vec<u8>,
}

impl Frame {
    pub fn new(kind: FrameType, stream_id: u32, payload: Vec<u8>) -> Result<Self, GatewayError> {
        if payload.len() > MAX_FRAME_PAYLOAD {
            return Err(GatewayError::TooLarge(payload.len()));
        }
        Ok(Self {
            version: FRAME_VERSION,
            kind: kind as u8,
            flags: 0,
            stream_id,
            payload,
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + self.payload.len());
        out.push(self.version);
        out.push(self.kind);
        out.extend_from_slice(&self.flags.to_be_bytes());
        out.extend_from_slice(&self.stream_id.to_be_bytes());
        out.extend_from_slice(&(self.payload.len() as u32).to_be_bytes());
        out.extend_from_slice(&self.payload);
        out
    }

    pub fn decode(buf: &[u8]) -> Result<(Self, usize), GatewayError> {
        if buf.len() < 12 {
            return Err(GatewayError::InvalidFrame("truncated header".into()));
        }
        let version = buf[0];
        if version != FRAME_VERSION {
            return Err(GatewayError::InvalidFrame(format!(
                "unsupported version {version}"
            )));
        }
        let kind = buf[1];
        let _ = FrameType::from_u8(kind)?;
        let flags = u16::from_be_bytes([buf[2], buf[3]]);
        let stream_id = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
        let len = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]) as usize;
        if len > MAX_FRAME_PAYLOAD {
            return Err(GatewayError::TooLarge(len));
        }
        if buf.len() < 12 + len {
            return Err(GatewayError::InvalidFrame("truncated payload".into()));
        }
        let payload = buf[12..12 + len].to_vec();
        Ok((
            Self {
                version,
                kind,
                flags,
                stream_id,
                payload,
            },
            12 + len,
        ))
    }
}

pub fn generate_enrollment_token() -> (String, String) {
    let mut raw = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw);
    let token = hex::encode(raw);
    let hash = hash_token(&token);
    (token, hash)
}

pub fn hash_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frame_roundtrip() {
        let frame = Frame::new(FrameType::RpcRequest, 7, b"hello".to_vec()).unwrap();
        let encoded = frame.encode();
        let (decoded, used) = Frame::decode(&encoded).unwrap();
        assert_eq!(decoded, frame);
        assert_eq!(used, encoded.len());
    }
    #[test]
    fn rejects_truncated_and_large() {
        assert!(Frame::decode(&[1, 2, 3]).is_err());
        assert!(Frame::new(FrameType::StreamData, 1, vec![0; MAX_FRAME_PAYLOAD + 1]).is_err());
    }
    #[test]
    fn enrollment_token_is_hashed() {
        let (token, hash) = generate_enrollment_token();
        assert_eq!(token.len(), 64);
        assert_eq!(hash, hash_token(&token));
    }
}
