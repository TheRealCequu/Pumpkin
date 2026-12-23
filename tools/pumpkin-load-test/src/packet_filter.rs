//! Cuts what a server sends into packets. A bot in a crowd gets thousands of them per second and
//! reads very few, so the others are skipped without looking at more than their id.

use pumpkin_protocol::{
    codec::var_int::VarInt,
    ser::{NetworkReadExt, ReadingError},
};

/// More than the play state has packets.
const IDS: usize = 256;

pub struct PacketFilter {
    /// Whether every packet has the length of its uncompressed data in front.
    compression: bool,
    wanted: [bool; IDS],
    /// Packets that were not compressed, by id.
    counts: [u64; IDS],
    /// The start of a packet whose rest is still on the way.
    partial: Vec<u8>,
    /// What is still on the way of a packet that nobody wants.
    skip: usize,
    pub packets: u64,
    /// The ones above the compression threshold.
    pub compressed: u64,
}

struct Header {
    /// `None` for compressed packets.
    id: Option<i32>,
    payload: usize,
    end: usize,
}

impl PacketFilter {
    pub fn new(compression: bool, wanted: &[i32]) -> Self {
        let mut ids = [false; IDS];
        for id in wanted {
            if let Some(wanted) = usize::try_from(*id).ok().and_then(|id| ids.get_mut(id)) {
                *wanted = true;
            }
        }
        Self {
            compression,
            wanted: ids,
            counts: [0; IDS],
            partial: Vec::new(),
            skip: 0,
            packets: 0,
            compressed: 0,
        }
    }

    /// How many packets with one of these ids came, except for compressed ones.
    pub fn count(&self, ids: &[i32]) -> u64 {
        let count = |id: &i32| self.counts.get(usize::try_from(*id).ok()?);
        ids.iter().filter_map(count).sum()
    }

    /// Calls `handle` with id and payload of every wanted packet that is complete with `data`.
    ///
    /// Compressed packets are never wanted: what a bot has to answer is far below the threshold.
    pub fn feed(
        &mut self,
        data: &[u8],
        handle: impl FnMut(i32, &[u8]) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.partial.is_empty() {
            let used = self.cut(data, handle)?;
            self.partial.extend_from_slice(&data[used..]);
        } else {
            let mut joined = std::mem::take(&mut self.partial);
            joined.extend_from_slice(data);
            let used = self.cut(&joined, handle)?;
            joined.drain(..used);
            self.partial = joined;
        }
        Ok(())
    }

    /// Returns how much of `data` is done. The rest is the start of a packet.
    fn cut(
        &mut self,
        data: &[u8],
        mut handle: impl FnMut(i32, &[u8]) -> Result<(), String>,
    ) -> Result<usize, String> {
        let mut at = 0;
        loop {
            let skipped = self.skip.min(data.len() - at);
            self.skip -= skipped;
            at += skipped;
            let rest = &data[at..];
            let Some(header) = self.header(rest)? else {
                return Ok(at);
            };
            let index = header.id.and_then(|id| usize::try_from(id).ok());
            if let Some(id) = header.id
                && index.is_some_and(|index| self.wanted.get(index) == Some(&true))
            {
                let Some(payload) = rest.get(header.payload..header.end) else {
                    return Ok(at);
                };
                handle(id, payload)?;
            }
            if let Some(count) = index.and_then(|index| self.counts.get_mut(index)) {
                *count += 1;
            }
            self.packets += 1;
            self.compressed += u64::from(header.id.is_none());
            self.skip = header.end;
        }
    }

    /// `None` if the header is not complete yet.
    fn header(&self, data: &[u8]) -> Result<Option<Header>, String> {
        let read = || -> Result<Header, ReadingError> {
            let mut rest = data;
            let length = rest.get_var_int()?.0;
            let end = data.len() - rest.len()
                + usize::try_from(length)
                    .map_err(|_| ReadingError::Message(format!("length {length}")))?;
            let compressed = self.compression && rest.get_var_int()? != VarInt(0);
            let id = if compressed {
                None
            } else {
                Some(rest.get_var_int()?.0)
            };
            let payload = data.len() - rest.len();
            if payload > end {
                return Err(ReadingError::Message(format!("length {length}")));
            }
            Ok(Header { id, payload, end })
        };
        match read() {
            Ok(header) => Ok(Some(header)),
            Err(ReadingError::CleanEOF(_) | ReadingError::Incomplete(_)) => Ok(None),
            Err(err) => Err(format!("Malformed packet: {err}")),
        }
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "a test fails by panicking")]
mod tests {
    use super::*;

    const KEEP_ALIVE: i32 = 0x2C;
    const MOVED: i32 = 0x35;
    const LATE_ID: i32 = 0x90;

    /// `[length][0][id][payload]`, the way packets below the threshold are sent.
    fn small(id: i32, payload: &[u8]) -> Vec<u8> {
        let mut body = vec![0];
        VarInt(id).encode(&mut body).unwrap();
        body.extend_from_slice(payload);
        framed(&body)
    }

    fn framed(body: &[u8]) -> Vec<u8> {
        let mut packet = Vec::new();
        VarInt(body.len() as i32).encode(&mut packet).unwrap();
        packet.extend_from_slice(body);
        packet
    }

    fn compressed(content: &[u8]) -> Vec<u8> {
        let mut body = Vec::new();
        VarInt(300).encode(&mut body).unwrap();
        body.extend_from_slice(content);
        framed(&body)
    }

    fn wanted_of(chunks: &[&[u8]], compression: bool) -> (Vec<(i32, Vec<u8>)>, [u64; 3]) {
        let mut filter = PacketFilter::new(compression, &[KEEP_ALIVE, LATE_ID]);
        let mut found = Vec::new();
        for chunk in chunks {
            let collect = |id, payload: &[u8]| {
                found.push((id, payload.to_vec()));
                Ok(())
            };
            filter.feed(chunk, collect).unwrap();
        }
        let moved = filter.count(&[MOVED]);
        (found, [filter.packets, filter.compressed, moved])
    }

    #[test]
    fn finds_the_wanted_packets_wherever_the_stream_is_cut() {
        let stream = [
            small(MOVED, &[KEEP_ALIVE as u8; 20]),
            small(KEEP_ALIVE, &[1, 2, 3, 4, 5, 6, 7, 8]),
            // Looks like a wanted packet inside.
            compressed(&[small(KEEP_ALIVE, &[9; 8]), vec![7; 150]].concat()),
            small(LATE_ID, &[5; 200]),
            small(MOVED, &[]),
            small(KEEP_ALIVE, &[8; 8]),
        ]
        .concat();
        let expected = vec![
            (KEEP_ALIVE, vec![1, 2, 3, 4, 5, 6, 7, 8]),
            (LATE_ID, vec![5; 200]),
            (KEEP_ALIVE, vec![8; 8]),
        ];
        for first in 0..=stream.len() {
            for second in [first, (first + 1).min(stream.len()), stream.len()] {
                let cuts = [&stream[..first], &stream[first..second], &stream[second..]];
                let found = wanted_of(&cuts, true);
                assert_eq!(
                    found,
                    (expected.clone(), [6, 1, 2]),
                    "cut at {first} and {second}"
                );
            }
        }
    }

    #[test]
    fn reads_streams_without_compression() {
        let stream = [
            framed(&[KEEP_ALIVE as u8, 1, 2]),
            framed(&[MOVED as u8, 3]),
            framed(&[KEEP_ALIVE as u8]),
        ]
        .concat();
        let expected = vec![(KEEP_ALIVE, vec![1, 2]), (KEEP_ALIVE, vec![])];
        assert_eq!(wanted_of(&[&stream], false), (expected, [3, 0, 1]));
    }
}
