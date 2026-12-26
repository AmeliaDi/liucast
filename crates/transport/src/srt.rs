use std::fmt;

use crate::TransportError;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SrtDataPacket {
    pub sequence: u32,
    pub position: u8,
    pub order: bool,
    pub encryption: u8,
    pub message_number: u32,
    pub timestamp: u32,
    pub socket_id: u32,
    pub payload: Vec<u8>,
}

impl SrtDataPacket {
    pub fn encode(&self) -> Result<Vec<u8>, TransportError> {
        if self.sequence > 0x7fff_ffff {
            return Err(TransportError::InvalidConfig(
                "SRT packet sequence exceeds 31 bits".into(),
            ));
        }
        if self.position > 3 || self.encryption > 3 || self.message_number > 0x03ff_ffff {
            return Err(TransportError::InvalidConfig(
                "SRT data header field out of range".into(),
            ));
        }
        let mut output = Vec::with_capacity(16 + self.payload.len());
        output.extend_from_slice(&(self.sequence & 0x7fff_ffff).to_be_bytes());
        let flags = (u32::from(self.position) << 30)
            | (u32::from(self.order) << 29)
            | (u32::from(self.encryption) << 27)
            | self.message_number;
        output.extend_from_slice(&flags.to_be_bytes());
        output.extend_from_slice(&self.timestamp.to_be_bytes());
        output.extend_from_slice(&self.socket_id.to_be_bytes());
        output.extend_from_slice(&self.payload);
        Ok(output)
    }

    pub fn decode(data: &[u8]) -> Result<Self, TransportError> {
        if data.len() < 16 {
            return Err(TransportError::InvalidConfig(
                "SRT data packet is shorter than its header".into(),
            ));
        }
        let first = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
        if first & 0x8000_0000 != 0 {
            return Err(TransportError::InvalidConfig(
                "expected an SRT data packet".into(),
            ));
        }
        let flags = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
        Ok(Self {
            sequence: first & 0x7fff_ffff,
            position: ((flags >> 30) & 3) as u8,
            order: (flags >> 29) & 1 != 0,
            encryption: ((flags >> 27) & 3) as u8,
            message_number: flags & 0x03ff_ffff,
            timestamp: u32::from_be_bytes([data[8], data[9], data[10], data[11]]),
            socket_id: u32::from_be_bytes([data[12], data[13], data[14], data[15]]),
            payload: data[16..].to_vec(),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SrtControlPacket {
    pub control_type: u16,
    pub subtype: u16,
    pub type_info: u32,
    pub timestamp: u32,
    pub socket_id: u32,
    pub payload: Vec<u8>,
}

impl SrtControlPacket {
    pub fn encode(&self) -> Vec<u8> {
        let mut output = Vec::with_capacity(16 + self.payload.len());
        let first =
            0x8000_0000_u32 | (u32::from(self.control_type) << 16) | u32::from(self.subtype);
        output.extend_from_slice(&first.to_be_bytes());
        output.extend_from_slice(&self.type_info.to_be_bytes());
        output.extend_from_slice(&self.timestamp.to_be_bytes());
        output.extend_from_slice(&self.socket_id.to_be_bytes());
        output.extend_from_slice(&self.payload);
        output
    }

    pub fn decode(data: &[u8]) -> Result<Self, TransportError> {
        if data.len() < 16 {
            return Err(TransportError::InvalidConfig(
                "SRT control packet is shorter than its header".into(),
            ));
        }
        let first = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
        if first & 0x8000_0000 == 0 {
            return Err(TransportError::InvalidConfig(
                "expected an SRT control packet".into(),
            ));
        }
        Ok(Self {
            control_type: ((first >> 16) & 0x7fff) as u16,
            subtype: first as u16,
            type_info: u32::from_be_bytes([data[4], data[5], data[6], data[7]]),
            timestamp: u32::from_be_bytes([data[8], data[9], data[10], data[11]]),
            socket_id: u32::from_be_bytes([data[12], data[13], data[14], data[15]]),
            payload: data[16..].to_vec(),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SrtHandshake {
    pub version: u32,
    pub encryption: u16,
    pub extension_flags: u16,
    pub initial_sequence: u32,
    pub mtu: u32,
    pub max_flow_window: u32,
    pub handshake_type: u32,
    pub socket_id: u32,
    pub syn_cookie: u32,
    pub peer_ip: [u8; 16],
}

impl SrtHandshake {
    pub const ENCODED_LEN: usize = 48;

    pub fn encode(&self) -> Vec<u8> {
        let mut output = Vec::with_capacity(Self::ENCODED_LEN);
        output.extend_from_slice(&self.version.to_be_bytes());
        output.extend_from_slice(&self.encryption.to_be_bytes());
        output.extend_from_slice(&self.extension_flags.to_be_bytes());
        for value in [
            self.initial_sequence,
            self.mtu,
            self.max_flow_window,
            self.handshake_type,
            self.socket_id,
            self.syn_cookie,
        ] {
            output.extend_from_slice(&value.to_be_bytes());
        }
        output.extend_from_slice(&self.peer_ip);
        output
    }

    pub fn decode(data: &[u8]) -> Result<Self, TransportError> {
        if data.len() < Self::ENCODED_LEN {
            return Err(TransportError::InvalidConfig(
                "SRT handshake is shorter than 48 bytes".into(),
            ));
        }
        let u32_at = |offset: usize| {
            u32::from_be_bytes([
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
            ])
        };
        let mut peer_ip = [0_u8; 16];
        peer_ip.copy_from_slice(&data[32..48]);
        Ok(Self {
            version: u32_at(0),
            encryption: u16::from_be_bytes([data[4], data[5]]),
            extension_flags: u16::from_be_bytes([data[6], data[7]]),
            initial_sequence: u32_at(8),
            mtu: u32_at(12),
            max_flow_window: u32_at(16),
            handshake_type: u32_at(20),
            socket_id: u32_at(24),
            syn_cookie: u32_at(28),
            peer_ip,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum SrtMode {
    Caller,
    Listener,
    Rendezvous,
}

#[derive(Clone)]
pub struct SrtConfig {
    pub mode: SrtMode,
    pub host: String,
    pub port: u16,
    pub stream_id: String,
    pub passphrase: Option<String>,
    pub latency_ms: u32,
}

impl fmt::Debug for SrtConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SrtConfig")
            .field("mode", &self.mode)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("stream_id", &self.stream_id)
            .field(
                "passphrase",
                &self.passphrase.as_ref().map(|_| "<redacted>"),
            )
            .field("latency_ms", &self.latency_ms)
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SrtSessionState {
    Idle,
    Induction,
    Conclusion,
    Connected,
    Closed,
}

pub struct SrtContract {
    pub state: SrtSessionState,
}

impl SrtContract {
    pub fn new() -> Self {
        Self {
            state: SrtSessionState::Idle,
        }
    }

    pub fn connect(&mut self, _config: &SrtConfig) -> Result<(), TransportError> {
        self.state = SrtSessionState::Induction;
        Err(TransportError::ContractOnly(
            "SRT handshake/ACK/loss recovery requires a native SRT runtime".into(),
        ))
    }
}

impl Default for SrtContract {
    fn default() -> Self {
        Self::new()
    }
}

pub struct SrtPacketizer {
    socket_id: u32,
    sequence: u32,
    message_number: u32,
}

impl SrtPacketizer {
    pub fn new(socket_id: u32) -> Self {
        Self {
            socket_id,
            sequence: 0,
            message_number: 0,
        }
    }

    pub fn packetize(
        &mut self,
        payload: &[u8],
        max_payload: usize,
        timestamp: u32,
    ) -> Result<Vec<SrtDataPacket>, TransportError> {
        if max_payload == 0 {
            return Err(TransportError::InvalidConfig(
                "SRT max payload must be non-zero".into(),
            ));
        }
        let chunks: Vec<&[u8]> = payload.chunks(max_payload).collect();
        let mut packets = Vec::with_capacity(chunks.len());
        for (index, chunk) in chunks.iter().enumerate() {
            let position = match (index == 0, index + 1 == chunks.len()) {
                (true, true) => 3,
                (true, false) => 2,
                (false, true) => 1,
                (false, false) => 0,
            };
            packets.push(SrtDataPacket {
                sequence: self.sequence & 0x7fff_ffff,
                position,
                order: true,
                encryption: 0,
                message_number: self.message_number & 0x03ff_ffff,
                timestamp,
                socket_id: self.socket_id,
                payload: (*chunk).to_vec(),
            });
            self.sequence = self.sequence.wrapping_add(1);
        }
        self.message_number = self.message_number.wrapping_add(1);
        Ok(packets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_and_control_packets_round_trip() {
        let data = SrtDataPacket {
            sequence: 42,
            position: 3,
            order: true,
            encryption: 0,
            message_number: 7,
            timestamp: 1234,
            socket_id: 99,
            payload: vec![1, 2, 3],
        };
        let decoded = SrtDataPacket::decode(&data.encode().unwrap()).unwrap();
        assert_eq!(decoded, data);
        let control = SrtControlPacket {
            control_type: 1,
            subtype: 0,
            type_info: 1,
            timestamp: 2,
            socket_id: 3,
            payload: vec![4],
        };
        assert_eq!(
            SrtControlPacket::decode(&control.encode()).unwrap(),
            control
        );
    }

    #[test]
    fn handshake_round_trip_and_packetizer_flags() {
        let handshake = SrtHandshake {
            version: 5,
            encryption: 0,
            extension_flags: 0,
            initial_sequence: 10,
            mtu: 1500,
            max_flow_window: 8192,
            handshake_type: 1,
            socket_id: 7,
            syn_cookie: 99,
            peer_ip: [0; 16],
        };
        assert_eq!(
            SrtHandshake::decode(&handshake.encode()).unwrap(),
            handshake
        );
        let mut packetizer = SrtPacketizer::new(7);
        let packets = packetizer.packetize(&[0; 10], 4, 123).unwrap();
        assert_eq!(packets.len(), 3);
        assert_eq!(packets[0].position, 2);
        assert_eq!(packets[1].position, 0);
        assert_eq!(packets[2].position, 1);
        assert!(packetizer.packetize(&[0; 10], 0, 123).is_err());
    }

    #[test]
    fn srt_contract_never_claims_a_live_session() {
        let mut contract = SrtContract::new();
        let config = SrtConfig {
            mode: SrtMode::Caller,
            host: "127.0.0.1".into(),
            port: 9000,
            stream_id: "live".into(),
            passphrase: Some("secret".into()),
            latency_ms: 120,
        };
        assert!(matches!(
            contract.connect(&config),
            Err(TransportError::ContractOnly(_))
        ));
        assert_eq!(contract.state, SrtSessionState::Induction);
        assert!(!format!("{config:?}").contains("secret"));
    }
}
