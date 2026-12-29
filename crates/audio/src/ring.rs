//! Bounded interleaved S16 ring buffer.
//!
//! Capacity is fixed at construction time; pushes never allocate. When the
//! ring is full the oldest sample is evicted and counted so callers can report
//! drop counters without stalling the capture thread.

#[derive(Clone, Debug)]
pub struct AudioRing {
    data: Vec<i16>,
    head: usize,
    len: usize,
    dropped: u64,
}

impl AudioRing {
    /// Creates a ring able to hold `capacity_samples` interleaved samples.
    pub fn with_capacity(capacity_samples: usize) -> Self {
        let capacity = capacity_samples.max(1);
        Self {
            data: vec![0_i16; capacity],
            head: 0,
            len: 0,
            dropped: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.data.len()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Number of oldest samples evicted because the ring was full.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }

    pub fn reset_counters(&mut self) {
        self.dropped = 0;
    }

    pub fn push(&mut self, sample: i16) {
        let capacity = self.data.len();
        if self.len == capacity {
            // Evict the oldest sample so live capture never backpressures.
            self.head = (self.head + 1) % capacity;
            self.len -= 1;
            self.dropped = self.dropped.saturating_add(1);
        }
        let tail = (self.head + self.len) % capacity;
        self.data[tail] = sample;
        self.len += 1;
    }

    pub fn push_slice(&mut self, samples: &[i16]) {
        for sample in samples {
            self.push(*sample);
        }
    }

    /// Pushes interleaved little-endian S16_LE bytes without an intermediate
    /// `Vec<i16>`. Returns the number of samples pushed.
    pub fn push_s16le(&mut self, bytes: &[u8]) -> usize {
        let mut pushed = 0;
        for pair in bytes.as_chunks::<2>().0 {
            self.push(i16::from_le_bytes([pair[0], pair[1]]));
            pushed += 1;
        }
        pushed
    }

    pub fn pop(&mut self) -> Option<i16> {
        if self.len == 0 {
            return None;
        }
        let sample = self.data[self.head];
        self.head = (self.head + 1) % self.data.len();
        self.len -= 1;
        Some(sample)
    }

    /// Removes up to `count` samples from the front and returns how many were
    /// actually removed.
    pub fn skip(&mut self, count: usize) -> usize {
        let removed = count.min(self.len);
        self.head = (self.head + removed) % self.data.len();
        self.len -= removed;
        removed
    }

    /// Reads the sample `offset` positions ahead of the front without
    /// consuming it.
    pub fn sample_at(&self, offset: usize) -> Option<i16> {
        if offset >= self.len {
            return None;
        }
        let capacity = self.data.len();
        let index = self.head + offset;
        Some(
            self.data[if index >= capacity {
                index - capacity
            } else {
                index
            }],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_drops_oldest_when_full_and_never_grows() {
        let mut ring = AudioRing::with_capacity(4);
        ring.push_slice(&[1, 2, 3, 4]);
        assert_eq!(ring.len(), 4);
        assert_eq!(ring.capacity(), 4);
        ring.push_slice(&[5, 6]);
        assert_eq!(ring.len(), 4);
        assert_eq!(ring.dropped(), 2);
        let drained: Vec<i16> = std::iter::from_fn(|| ring.pop()).collect();
        assert_eq!(drained, [3, 4, 5, 6]);
    }

    #[test]
    fn ring_wraps_and_reads_random_access_without_allocating() {
        let mut ring = AudioRing::with_capacity(5);
        ring.push_slice(&[10, 20, 30, 40, 50]);
        assert_eq!(ring.skip(3), 3);
        ring.push_slice(&[60, 70, 80]);
        // head is now at index 3, wrap-around data is [40, 50, 60, 70, 80]
        assert_eq!(ring.len(), 5);
        assert_eq!(ring.sample_at(0), Some(40));
        assert_eq!(ring.sample_at(4), Some(80));
        assert_eq!(ring.sample_at(5), None);
        let drained: Vec<i16> = std::iter::from_fn(|| ring.pop()).collect();
        assert_eq!(drained, [40, 50, 60, 70, 80]);
    }

    #[test]
    fn ring_accepts_s16le_bytes() {
        let mut ring = AudioRing::with_capacity(8);
        let bytes: Vec<u8> = [i16::MIN, -1, 0, 1, i16::MAX]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect();
        assert_eq!(ring.push_s16le(&bytes), 5);
        let drained: Vec<i16> = std::iter::from_fn(|| ring.pop()).collect();
        assert_eq!(drained, [i16::MIN, -1, 0, 1, i16::MAX]);
    }
}
