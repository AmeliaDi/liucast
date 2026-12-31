use std::num::NonZeroU32;
use std::time::Duration;

use liucast_net::{NetError, Transport};

use crate::chunk::{RtmpChunkWriter, RtmpMessage, MSG_ACKNOWLEDGEMENT};
use crate::RtmpError;

pub(crate) struct ControlTransport<T> {
    inner: T,
    writer: RtmpChunkWriter,
    received: u64,
    acknowledged: u64,
    window: Option<NonZeroU32>,
}

impl<T: Transport> ControlTransport<T> {
    pub(crate) fn new(inner: T) -> Self {
        Self {
            inner,
            writer: RtmpChunkWriter::new(128),
            received: 0,
            acknowledged: 0,
            window: None,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.writer = RtmpChunkWriter::new(128);
        self.received = 0;
        self.acknowledged = 0;
        self.window = None;
    }

    pub(crate) fn set_chunk_size(&mut self, size: usize) {
        self.writer.set_chunk_size(size);
    }

    pub(crate) fn set_ack_window(&mut self, window: NonZeroU32) -> Result<(), NetError> {
        self.window = Some(window);
        self.acknowledge_if_due()
    }

    pub(crate) fn send_message(
        &mut self,
        chunk_stream_id: u32,
        message: &RtmpMessage,
    ) -> Result<(), RtmpError> {
        let bytes = self.writer.encode_message(chunk_stream_id, message)?;
        self.inner.write_all(&bytes)?;
        self.inner.flush()?;
        Ok(())
    }

    pub(crate) fn into_inner(self) -> T {
        self.inner
    }

    fn acknowledge_if_due(&mut self) -> Result<(), NetError> {
        let Some(window) = self.window else {
            return Ok(());
        };
        if self.received.wrapping_sub(self.acknowledged) < u64::from(window.get()) {
            return Ok(());
        }
        let message = RtmpMessage {
            type_id: MSG_ACKNOWLEDGEMENT,
            stream_id: 0,
            timestamp: 0,
            // RTMP sequence numbers are modulo 2^32; internal accounting stays u64.
            payload: (self.received as u32).to_be_bytes().to_vec(),
        };
        let bytes = self
            .writer
            .encode_message(2, &message)
            .map_err(|_| NetError::Unsupported("RTMP acknowledgement encoding failed"))?;
        self.inner.write_all(&bytes)?;
        self.inner.flush()?;
        self.acknowledged = self.received;
        Ok(())
    }
}

impl<T: Transport> Transport for ControlTransport<T> {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, NetError> {
        let count = self.inner.read(buffer)?;
        self.received = self.received.wrapping_add(count as u64);
        // ACK while a message is incomplete: a peer can stop sending at its window.
        self.acknowledge_if_due()?;
        Ok(count)
    }

    fn write_all(&mut self, buffer: &[u8]) -> Result<(), NetError> {
        self.inner.write_all(buffer)
    }
    fn flush(&mut self) -> Result<(), NetError> {
        self.inner.flush()
    }
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> Result<(), NetError> {
        self.inner.set_read_timeout(timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::RtmpChunkDecoder;
    use liucast_net::MemoryTransport;

    #[test]
    fn ack_sequence_wraps_at_u32_and_reset_drops_old_window() {
        let mut transport = ControlTransport::new(MemoryTransport::new(vec![1; 12]));
        transport.received = u64::from(u32::MAX) - 2;
        transport.acknowledged = transport.received;
        transport.set_chunk_size(1);
        transport
            .set_ack_window(NonZeroU32::new(4).unwrap())
            .unwrap();
        assert_eq!(transport.read(&mut [0; 4]).unwrap(), 4);
        assert_eq!(transport.read(&mut [0; 4]).unwrap(), 4);
        transport.reset();
        assert_eq!(transport.read(&mut [0; 4]).unwrap(), 4);
        let written = transport.into_inner().written().to_vec();
        let mut input = MemoryTransport::new(written);
        let mut decoder = RtmpChunkDecoder::new();
        decoder.set_chunk_size(1);
        for sequence in [1_u32, 5] {
            let message = decoder.read_message(&mut input).unwrap();
            assert_eq!(message.type_id, MSG_ACKNOWLEDGEMENT);
            assert_eq!(message.stream_id, 0);
            assert_eq!(message.payload, sequence.to_be_bytes());
        }
        assert_eq!(
            input.read(&mut [0; 1]).unwrap(),
            0,
            "reset must not reuse the old window"
        );
    }

    struct FailAck(MemoryTransport);

    impl Transport for FailAck {
        fn read(&mut self, buffer: &mut [u8]) -> Result<usize, NetError> {
            self.0.read(buffer)
        }
        fn write_all(&mut self, _: &[u8]) -> Result<(), NetError> {
            Err(NetError::Io("fixture ACK write failure".into()))
        }
        fn flush(&mut self) -> Result<(), NetError> {
            panic!("must not flush a failed ACK write")
        }
    }

    #[test]
    fn failed_ack_write_is_reported_and_not_marked_acknowledged() {
        let mut transport = ControlTransport::new(FailAck(MemoryTransport::new(vec![1; 4])));
        transport
            .set_ack_window(NonZeroU32::new(4).unwrap())
            .unwrap();
        assert!(
            matches!(transport.read(&mut [0; 4]), Err(NetError::Io(message)) if message == "fixture ACK write failure")
        );
        assert_eq!(transport.acknowledged, 0);
        assert_eq!(transport.received, 4);
    }
}
