//! Discord's `zlib-stream` transport compression.
//!
//! With `compress=zlib-stream`, the whole connection is one zlib stream.
//! Every payload is sent as one or more binary frames, and the last frame of
//! a payload ends with the zlib sync flush marker `00 00 ff ff`. The
//! decompression context has to live for the whole connection, since later
//! payloads refer back to earlier data.

use flate2::{Decompress, FlushDecompress};

use crate::{Error, Result};

const SYNC_FLUSH: [u8; 4] = [0x00, 0x00, 0xff, 0xff];

/// The biggest decompressed payload we accept. A large account's READY is
/// around 20 MB; this leaves plenty of room while keeping a broken or
/// hostile stream from using unbounded memory.
const MAX_PAYLOAD: usize = 256 * 1024 * 1024;

/// Upper bound for the first allocation. Compressed input can be up to
/// `MAX_PAYLOAD`, and reserving a multiple of that up front would be about 1 GB.
const MAX_INITIAL_CAPACITY: usize = 16 * 1024 * 1024;

pub(crate) struct Inflater {
    zlib: Decompress,
    pending: Vec<u8>,
}

impl Inflater {
    pub fn new() -> Self {
        Self {
            zlib: Decompress::new(true),
            pending: Vec::new(),
        }
    }

    /// Feeds one binary frame. Returns the payload once its last frame has
    /// arrived.
    pub fn feed(&mut self, frame: &[u8]) -> Result<Option<String>> {
        self.pending.extend_from_slice(frame);
        if self.pending.len() > MAX_PAYLOAD {
            return Err(Error::Gateway("compressed payload is too big".into()));
        }
        if !self.pending.ends_with(&SYNC_FLUSH) {
            return Ok(None);
        }
        let input = std::mem::take(&mut self.pending);
        let output = self.inflate(&input)?;
        String::from_utf8(output)
            .map(Some)
            .map_err(|_| Error::Gateway("payload isn't valid utf-8".into()))
    }

    fn inflate(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        let mut output = Vec::with_capacity(initial_capacity(input.len()));
        let mut offset = 0;
        loop {
            if output.capacity() - output.len() < 32 * 1024 {
                output.reserve(output.len().max(64 * 1024));
            }
            let (in_before, out_before) = (self.zlib.total_in(), self.zlib.total_out());
            self.zlib
                .decompress_vec(&input[offset..], &mut output, FlushDecompress::Sync)
                .map_err(|e| Error::Gateway(format!("couldn't decompress payload: {e}")))?;
            // The totals only grow by what fits in `input` and `output`, so these fit in usize.
            let consumed = (self.zlib.total_in() - in_before) as usize;
            let produced = (self.zlib.total_out() - out_before) as usize;
            offset += consumed;

            if output.len() > MAX_PAYLOAD {
                return Err(Error::Gateway("payload is too big".into()));
            }
            // Done once all input is used and zlib has nothing left to give.
            let room_left = output.capacity() > output.len();
            if offset >= input.len() && room_left {
                return Ok(output);
            }
            if consumed == 0 && produced == 0 {
                return Err(Error::Gateway("compressed payload is incomplete".into()));
            }
        }
    }
}

/// JSON usually inflates to about four times its compressed size.
fn initial_capacity(compressed: usize) -> usize {
    compressed.saturating_mul(4).min(MAX_INITIAL_CAPACITY)
}

#[cfg(test)]
mod tests {
    use flate2::{Compress, Compression, FlushCompress};

    use super::*;

    /// Compresses payloads the way Discord does: one zlib stream, a sync
    /// flush after each payload.
    struct Sender(Compress);

    impl Sender {
        fn new() -> Self {
            Self(Compress::new(Compression::default(), true))
        }

        fn payload(&mut self, text: &str) -> Vec<u8> {
            let mut out = Vec::with_capacity(text.len() + 1024);
            let mut offset = 0;
            loop {
                if out.capacity() - out.len() < 1024 {
                    out.reserve(64 * 1024);
                }
                let before = self.0.total_in();
                self.0
                    .compress_vec(&text.as_bytes()[offset..], &mut out, FlushCompress::Sync)
                    .unwrap();
                offset += (self.0.total_in() - before) as usize;
                if offset >= text.len() && out.ends_with(&SYNC_FLUSH) {
                    return out;
                }
            }
        }
    }

    #[test]
    fn payloads_share_one_stream() {
        let mut sender = Sender::new();
        let mut inflater = Inflater::new();
        let first = r#"{"op":10,"d":{"heartbeat_interval":41250}}"#;
        let second = r#"{"op":11,"d":null}"#;
        assert_eq!(
            inflater.feed(&sender.payload(first)).unwrap().as_deref(),
            Some(first)
        );
        assert_eq!(
            inflater.feed(&sender.payload(second)).unwrap().as_deref(),
            Some(second)
        );
    }

    #[test]
    fn payload_split_over_frames() {
        let mut sender = Sender::new();
        let mut inflater = Inflater::new();
        // Big and repetitive, like READY.
        let big = format!(
            r#"{{"op":0,"t":"READY","d":[{}]}}"#,
            r#"{"name":"general"},"#.repeat(50_000)
        );
        let compressed = sender.payload(&big);
        assert!(compressed.len() < big.len() / 10, "should compress well");
        let (a, b) = compressed.split_at(compressed.len() / 2);
        assert_eq!(inflater.feed(a).unwrap(), None);
        assert_eq!(inflater.feed(b).unwrap().as_deref(), Some(big.as_str()));
    }

    #[test]
    fn first_allocation_is_bounded() {
        assert_eq!(initial_capacity(1000), 4000);
        assert_eq!(initial_capacity(MAX_PAYLOAD), MAX_INITIAL_CAPACITY);
        assert_eq!(initial_capacity(usize::MAX), MAX_INITIAL_CAPACITY);
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        let mut inflater = Inflater::new();
        let mut garbage = vec![0x12, 0x34, 0x56, 0x78, 0x9a];
        garbage.extend_from_slice(&SYNC_FLUSH);
        assert!(inflater.feed(&garbage).is_err());
    }
}
