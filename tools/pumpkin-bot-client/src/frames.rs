//! Reads the packets a bot needs and skips the big ones unopened.

use std::io::Read;

use bytes::{Buf, Bytes, BytesMut};
use tokio::io::{AsyncRead, AsyncReadExt};

/// Nothing a bot reacts to is bigger. Compressed packets above are never inflated.
const INTERESTING_BYTES: usize = 1024;
/// Vanilla `Varint21FrameDecoder.MAX_VARINT21_BYTES`.
const MAX_LENGTH_BYTES: usize = 3;
const READ_BYTES: usize = 16 * 1024;

#[derive(Default)]
pub struct FrameReader {
    buffer: BytesMut,
    /// Bytes of a skipped packet that have not arrived yet.
    skip: usize,
    compressed: bool,
}

impl FrameReader {
    #[must_use]
    pub fn new(compressed: bool) -> Self {
        Self {
            compressed,
            ..Self::default()
        }
    }

    /// Waits for data and returns its size, 0 at the end of the connection. Can be cancelled.
    pub async fn fill(&mut self, reader: &mut (impl AsyncRead + Unpin)) -> std::io::Result<usize> {
        self.buffer.reserve(READ_BYTES);
        let read = reader.read_buf(&mut self.buffer).await?;
        let skipped = self.skip.min(self.buffer.len());
        self.buffer.advance(skipped);
        self.skip -= skipped;
        Ok(read)
    }

    /// The next small packet that has arrived whole, as id and payload.
    pub fn next_packet(&mut self) -> Result<Option<(i32, Bytes)>, String> {
        loop {
            let Some((length, header)) = var_int(&self.buffer, MAX_LENGTH_BYTES)? else {
                return Ok(None);
            };
            let end = header + length;
            // The uncompressed size is enough to know whether the rest matters.
            let size = if self.compressed {
                let Some((size, bytes)) = var_int(&self.buffer[header..], MAX_LENGTH_BYTES + 1)?
                else {
                    return Ok(None);
                };
                Some((size, header + bytes))
            } else {
                None
            };
            if size.map_or(length, |(size, _)| size) > INTERESTING_BYTES {
                let skipped = end.min(self.buffer.len());
                self.buffer.advance(skipped);
                self.skip = end - skipped;
                continue;
            }
            if self.buffer.len() < end {
                return Ok(None);
            }
            let mut packet = self.buffer.split_to(end);
            packet.advance(size.map_or(header, |(_, start)| start));
            let mut packet = packet.freeze();
            if let Some((size, _)) = size
                && size > 0
            {
                packet = inflate(&packet, size)?;
            }
            let Some((id, bytes)) = var_int(&packet, MAX_LENGTH_BYTES)? else {
                return Err("A packet without an id".to_owned());
            };
            packet.advance(bytes);
            return Ok(Some((id as i32, packet)));
        }
    }
}

fn inflate(packet: &[u8], size: usize) -> Result<Bytes, String> {
    let mut inflated = Vec::with_capacity(size);
    flate2::read::ZlibDecoder::new(packet)
        .take(size as u64)
        .read_to_end(&mut inflated)
        .map_err(|err| format!("Failed to inflate a packet: {err}"))?;
    Ok(inflated.into())
}

/// The value and its size in bytes, `None` while it is incomplete.
fn var_int(bytes: &[u8], max_bytes: usize) -> Result<Option<(usize, usize)>, String> {
    let mut value = 0;
    for (index, byte) in bytes.iter().take(max_bytes).enumerate() {
        value |= usize::from(byte & 0x7F) << (7 * index);
        if byte & 0x80 == 0 {
            return Ok(Some((value, index + 1)));
        }
    }
    if bytes.len() >= max_bytes {
        return Err("Malformed packet length".to_owned());
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Big packets, compressed and not, are skipped wherever the network cuts the stream.
    #[tokio::test]
    async fn finds_the_small_packets_between_big_ones() {
        let mut stream = vec![3, 0, 0x2A, 7]; // uncompressed, id 0x2A
        stream.extend([0x84, 0x10, 0x80, 0x40]); // 2052 bytes, 8192 when inflated
        stream.extend(vec![0xFF; 2050]);
        stream.extend([4, 0, 0x81, 0x01, 9]); // id 129
        for cut in 1..40 {
            let mut frames = FrameReader::new(true);
            let mut found = Vec::new();
            for piece in stream.chunks(cut) {
                assert_eq!(frames.fill(&mut &piece[..]).await.unwrap(), piece.len());
                while let Some((id, payload)) = frames.next_packet().unwrap() {
                    found.push((id, payload.to_vec()));
                }
            }
            assert_eq!(found, [(0x2A, vec![7]), (129, vec![9])], "cut {cut}");
        }
    }
}
