use std::collections::HashMap;

use liucast_encoding::ByteWriter;
use liucast_net::{NetError, Transport};

use crate::RtmpError;

pub const DEFAULT_CHUNK_SIZE: usize = 128;
/// Upper bound accepted from a peer `Set Chunk Size` message (16 MiB).
pub const MAX_PEER_CHUNK_SIZE: usize = 16 * 1024 * 1024;
pub const MSG_SET_CHUNK_SIZE: u8 = 1;
pub const MSG_ACKNOWLEDGEMENT: u8 = 3;
pub const MSG_USER_CONTROL: u8 = 4;
pub const MSG_WINDOW_ACKNOWLEDGEMENT_SIZE: u8 = 5;
pub const MSG_AUDIO: u8 = 8;
pub const MSG_VIDEO: u8 = 9;
pub const MSG_DATA_AMF0: u8 = 18;
pub const MSG_COMMAND_AMF0: u8 = 20;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RtmpMessage {
    pub type_id: u8,
    pub stream_id: u32,
    pub timestamp: u32,
    pub payload: Vec<u8>,
}

pub struct RtmpChunkWriter {
    chunk_size: usize,
}

impl RtmpChunkWriter {
    pub fn new(chunk_size: usize) -> Self {
        Self {
            chunk_size: chunk_size.max(1),
        }
    }

    pub fn set_chunk_size(&mut self, chunk_size: usize) {
        self.chunk_size = chunk_size.max(1);
    }

    // TODO(opt-hw): chunks allocate a new Vec per message; consider reusable scratch
    // buffers and vectored writes before optimizing chunk header encoding.
    pub fn encode_message(
        &self,
        chunk_stream_id: u32,
        message: &RtmpMessage,
    ) -> Result<Vec<u8>, RtmpError> {
        if message.payload.len() > 0xff_ffff {
            return Err(RtmpError::Encode("message exceeds 24-bit RTMP length"));
        }
        let mut output = ByteWriter::new();
        let timestamp = message.timestamp;
        let extended = timestamp >= 0x00ff_ffff;
        let base_timestamp = if extended { 0x00ff_ffff } else { timestamp };

        write_basic_header(&mut output, 0, chunk_stream_id);
        write_u24(&mut output, base_timestamp);
        write_u24(&mut output, message.payload.len() as u32);
        output.push_u8(message.type_id);
        output.push_u32_le(message.stream_id);
        if extended {
            output.push_u32_be(timestamp);
        }

        let first_len = self.chunk_size.min(message.payload.len());
        output.push_bytes(&message.payload[..first_len]);
        let mut offset = first_len;
        while offset < message.payload.len() {
            write_basic_header(&mut output, 3, chunk_stream_id);
            if extended {
                output.push_u32_be(timestamp);
            }
            let end = (offset + self.chunk_size).min(message.payload.len());
            output.push_bytes(&message.payload[offset..end]);
            offset = end;
        }
        Ok(output.into_vec())
    }
}

pub struct RtmpChunkDecoder {
    chunk_size: usize,
    streams: HashMap<u32, ChunkStreamState>,
}

impl RtmpChunkDecoder {
    pub fn new() -> Self {
        Self {
            chunk_size: DEFAULT_CHUNK_SIZE,
            streams: HashMap::new(),
        }
    }

    pub fn set_chunk_size(&mut self, chunk_size: usize) {
        self.chunk_size = chunk_size.max(1);
    }

    // TODO(opt-hw): chunk input performs many tiny reads through the Transport
    // trait; add buffered reads before considering SIMD payload processing.
    pub fn read_message<T: Transport>(
        &mut self,
        transport: &mut T,
    ) -> Result<RtmpMessage, RtmpError> {
        loop {
            let first = read_exact(transport, 1)?[0];
            let format = first >> 6;
            let mut chunk_stream_id = u32::from(first & 0x3f);
            if chunk_stream_id == 0 {
                chunk_stream_id = 64 + u32::from(read_exact(transport, 1)?[0]);
            } else if chunk_stream_id == 1 {
                let bytes = read_exact(transport, 2)?;
                chunk_stream_id = 64 + u32::from(bytes[0]) + u32::from(bytes[1]) * 256;
            }

            let state = self.streams.entry(chunk_stream_id).or_default();
            match format {
                0 => {
                    let timestamp = read_u24(transport)?;
                    let length = read_u24(transport)? as usize;
                    let type_id = read_exact(transport, 1)?[0];
                    let stream_id = u32::from_le_bytes(
                        read_exact(transport, 4)?
                            .try_into()
                            .map_err(|_| RtmpError::Protocol("bad stream id"))?,
                    );
                    let extended = timestamp == 0x00ff_ffff;
                    let timestamp = if extended {
                        read_u32_be(transport)?
                    } else {
                        timestamp
                    };
                    state.message_length = length;
                    state.type_id = type_id;
                    state.stream_id = stream_id;
                    state.timestamp = timestamp;
                    state.extended_timestamp = extended;
                    state.remaining = length;
                    state.payload.clear();
                }
                1 => {
                    let delta = read_u24(transport)?;
                    let length = read_u24(transport)? as usize;
                    let type_id = read_exact(transport, 1)?[0];
                    let extended = delta == 0x00ff_ffff;
                    let delta = if extended {
                        read_u32_be(transport)?
                    } else {
                        delta
                    };
                    state.message_length = length;
                    state.type_id = type_id;
                    state.timestamp = state.timestamp.wrapping_add(delta);
                    state.extended_timestamp = extended;
                    state.remaining = length;
                    state.payload.clear();
                }
                2 => {
                    let delta = read_u24(transport)?;
                    let extended = delta == 0x00ff_ffff;
                    let delta = if extended {
                        read_u32_be(transport)?
                    } else {
                        delta
                    };
                    state.timestamp = state.timestamp.wrapping_add(delta);
                    state.extended_timestamp = extended;
                    state.remaining = state.message_length;
                    state.payload.clear();
                }
                3 => {
                    if state.extended_timestamp {
                        let _ = read_u32_be(transport)?;
                    }
                    if state.remaining == 0 {
                        state.timestamp = state.timestamp.wrapping_add(state.timestamp_delta);
                        state.remaining = state.message_length;
                        state.payload.clear();
                    }
                }
                _ => return Err(RtmpError::Protocol("invalid chunk format")),
            }

            if format == 0 {
                state.timestamp_delta = 0;
            } else if format == 1 || format == 2 {
                state.timestamp_delta = state.timestamp.wrapping_sub(state.previous_timestamp);
                state.previous_timestamp = state.timestamp;
            } else if state.remaining == state.message_length {
                state.previous_timestamp = state.timestamp;
            }

            if state.remaining == 0 {
                let message = RtmpMessage {
                    type_id: state.type_id,
                    stream_id: state.stream_id,
                    timestamp: state.timestamp,
                    payload: core::mem::take(&mut state.payload),
                };
                self.apply_peer_chunk_size(&message);
                return Ok(message);
            }

            let chunk_len = self.chunk_size.min(state.remaining);
            let bytes = read_exact(transport, chunk_len)?;
            state.payload.extend_from_slice(&bytes);
            state.remaining -= chunk_len;

            if state.remaining == 0 {
                let message = RtmpMessage {
                    type_id: state.type_id,
                    stream_id: state.stream_id,
                    timestamp: state.timestamp,
                    payload: core::mem::take(&mut state.payload),
                };
                self.apply_peer_chunk_size(&message);
                return Ok(message);
            }
        }
    }

    /// Applies a peer `Set Chunk Size` message. Zero or huge values would
    /// stall the decoder (`chunk_len == 0` never consumes input) or allow an
    /// unbounded read, so they are ignored and the current size is kept.
    fn apply_peer_chunk_size(&mut self, message: &RtmpMessage) {
        if message.type_id != MSG_SET_CHUNK_SIZE || message.payload.len() < 4 {
            return;
        }
        let Ok(bytes) = message.payload[..4].try_into() else {
            return;
        };
        let size = u32::from_be_bytes(bytes) as usize;
        if (1..=MAX_PEER_CHUNK_SIZE).contains(&size) {
            self.chunk_size = size;
        }
    }
}

#[derive(Default)]
struct ChunkStreamState {
    timestamp: u32,
    timestamp_delta: u32,
    previous_timestamp: u32,
    message_length: usize,
    type_id: u8,
    stream_id: u32,
    remaining: usize,
    payload: Vec<u8>,
    extended_timestamp: bool,
}

fn write_basic_header(output: &mut ByteWriter, format: u8, chunk_stream_id: u32) {
    if chunk_stream_id < 64 {
        output.push_u8((format << 6) | chunk_stream_id as u8);
    } else if chunk_stream_id < 320 {
        output.push_u8(format << 6);
        output.push_u8((chunk_stream_id - 64) as u8);
    } else {
        output.push_u8((format << 6) | 1);
        let value = chunk_stream_id - 64;
        output.push_u8((value & 0xff) as u8);
        output.push_u8((value >> 8) as u8);
    }
}

fn write_u24(output: &mut ByteWriter, value: u32) {
    output.push_u8((value >> 16) as u8);
    output.push_u8((value >> 8) as u8);
    output.push_u8(value as u8);
}

pub(crate) fn read_exact<T: Transport>(
    transport: &mut T,
    len: usize,
) -> Result<Vec<u8>, RtmpError> {
    let mut buffer = vec![0_u8; len];
    let mut offset = 0;
    while offset < len {
        match transport.read(&mut buffer[offset..])? {
            0 => return Err(NetError::Closed.into()),
            read => offset += read,
        }
    }
    Ok(buffer)
}

fn read_u24<T: Transport>(transport: &mut T) -> Result<u32, RtmpError> {
    let bytes = read_exact(transport, 3)?;
    Ok((u32::from(bytes[0]) << 16) | (u32::from(bytes[1]) << 8) | u32::from(bytes[2]))
}

fn read_u32_be<T: Transport>(transport: &mut T) -> Result<u32, RtmpError> {
    let bytes = read_exact(transport, 4)?;
    Ok(u32::from_be_bytes(bytes.try_into().unwrap()))
}

impl Default for RtmpChunkDecoder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_net::MemoryTransport;

    #[test]
    fn chunk_round_trip_for_multi_chunk_message() {
        let payload: Vec<u8> = (0..1000).map(|index| (index % 251) as u8).collect();
        let message = RtmpMessage {
            type_id: MSG_VIDEO,
            stream_id: 1,
            timestamp: 1234,
            payload: payload.clone(),
        };
        let writer = RtmpChunkWriter::new(128);
        let bytes = writer.encode_message(6, &message).unwrap();
        let mut transport = MemoryTransport::new(bytes);
        let mut decoder = RtmpChunkDecoder::new();
        let decoded = decoder.read_message(&mut transport).unwrap();
        assert_eq!(decoded, message);
    }

    #[test]
    fn chunk_round_trip_with_extended_timestamp() {
        let message = RtmpMessage {
            type_id: MSG_AUDIO,
            stream_id: 1,
            timestamp: 0x01ff_ffff,
            payload: vec![1, 2, 3],
        };
        let writer = RtmpChunkWriter::new(2);
        let bytes = writer.encode_message(5, &message).unwrap();
        let mut transport = MemoryTransport::new(bytes);
        let mut decoder = RtmpChunkDecoder::new();
        decoder.set_chunk_size(2);
        assert_eq!(decoder.read_message(&mut transport).unwrap(), message);
    }

    #[test]
    fn zero_chunk_size_from_peer_is_ignored_and_keeps_decoding() {
        // A peer sending `Set Chunk Size = 0` used to make `chunk_len = 0`
        // and spin forever without consuming input.
        let mut bytes = RtmpChunkWriter::new(128)
            .encode_message(
                2,
                &RtmpMessage {
                    type_id: MSG_SET_CHUNK_SIZE,
                    stream_id: 0,
                    timestamp: 0,
                    payload: vec![0, 0, 0, 0],
                },
            )
            .unwrap();
        let video = RtmpMessage {
            type_id: MSG_VIDEO,
            stream_id: 1,
            timestamp: 0,
            payload: vec![1, 2, 3],
        };
        bytes.extend_from_slice(&RtmpChunkWriter::new(128).encode_message(2, &video).unwrap());
        let mut transport = MemoryTransport::new(bytes);
        let mut decoder = RtmpChunkDecoder::new();
        let first = decoder.read_message(&mut transport).unwrap();
        assert_eq!(first.type_id, MSG_SET_CHUNK_SIZE);
        let second = decoder.read_message(&mut transport).unwrap();
        assert_eq!(second, video);
    }

    #[test]
    fn huge_chunk_size_from_peer_is_capped() {
        let mut bytes = RtmpChunkWriter::new(128)
            .encode_message(
                2,
                &RtmpMessage {
                    type_id: MSG_SET_CHUNK_SIZE,
                    stream_id: 0,
                    timestamp: 0,
                    payload: u32::MAX.to_be_bytes().to_vec(),
                },
            )
            .unwrap();
        let video = RtmpMessage {
            type_id: MSG_VIDEO,
            stream_id: 1,
            timestamp: 0,
            payload: vec![1, 2, 3],
        };
        bytes.extend_from_slice(&RtmpChunkWriter::new(128).encode_message(2, &video).unwrap());
        let mut transport = MemoryTransport::new(bytes);
        let mut decoder = RtmpChunkDecoder::new();
        assert!(decoder.read_message(&mut transport).is_ok());
        assert!(decoder.chunk_size <= MAX_PEER_CHUNK_SIZE);
        assert_eq!(decoder.read_message(&mut transport).unwrap(), video);
    }

    #[test]
    fn valid_chunk_size_from_peer_is_applied() {
        let mut bytes = RtmpChunkWriter::new(128)
            .encode_message(
                2,
                &RtmpMessage {
                    type_id: MSG_SET_CHUNK_SIZE,
                    stream_id: 0,
                    timestamp: 0,
                    payload: 4_096_u32.to_be_bytes().to_vec(),
                },
            )
            .unwrap();
        let video = RtmpMessage {
            type_id: MSG_VIDEO,
            stream_id: 1,
            timestamp: 0,
            payload: vec![7; 5_000],
        };
        bytes.extend_from_slice(
            &RtmpChunkWriter::new(4_096)
                .encode_message(2, &video)
                .unwrap(),
        );
        let mut transport = MemoryTransport::new(bytes);
        let mut decoder = RtmpChunkDecoder::new();
        assert_eq!(
            decoder.read_message(&mut transport).unwrap().type_id,
            MSG_SET_CHUNK_SIZE
        );
        assert_eq!(decoder.chunk_size, 4_096);
        assert_eq!(decoder.read_message(&mut transport).unwrap(), video);
    }

    #[test]
    fn short_set_chunk_size_payload_is_ignored() {
        let mut bytes = RtmpChunkWriter::new(128)
            .encode_message(
                2,
                &RtmpMessage {
                    type_id: MSG_SET_CHUNK_SIZE,
                    stream_id: 0,
                    timestamp: 0,
                    payload: vec![0, 0],
                },
            )
            .unwrap();
        let video = RtmpMessage {
            type_id: MSG_VIDEO,
            stream_id: 1,
            timestamp: 0,
            payload: vec![9; 300],
        };
        bytes.extend_from_slice(&RtmpChunkWriter::new(128).encode_message(2, &video).unwrap());
        let mut transport = MemoryTransport::new(bytes);
        let mut decoder = RtmpChunkDecoder::new();
        assert_eq!(
            decoder.read_message(&mut transport).unwrap().type_id,
            MSG_SET_CHUNK_SIZE
        );
        assert_eq!(decoder.chunk_size, DEFAULT_CHUNK_SIZE);
        assert_eq!(decoder.read_message(&mut transport).unwrap(), video);
    }

    #[test]
    fn random_bytes_never_panic_or_hang() {
        let mut state = 0x1234_5678_9abc_def0_u64;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            state >> 16
        };
        for _ in 0..2_000 {
            let len = (next() % 64) as usize;
            let data: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            let mut transport = MemoryTransport::new(data);
            let mut decoder = RtmpChunkDecoder::new();
            let _ = decoder.read_message(&mut transport);
        }
    }
}
