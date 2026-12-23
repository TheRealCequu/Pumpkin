# rtc-sctp

A copy of [rtc-sctp](https://github.com/webrtc-rs/rtc) 0.21.4 (MIT or Apache-2.0, by Rain Liu and
the WebRTC.rs authors) without its examples. Bedrock clients connect through it.

One thing differs: `src/queue/pending_queue.rs` limits how many stream resets may wait
(`MAX_WAITING_RESET_MARKERS`). In the original a client can fill the memory with them before it has
logged in. `resets_queued_for_a_peer_are_bounded` in `src/association/reset_bounds_test.rs` covers it.
Run the tests of the crate from a copy of this directory outside the repository.

Versions up to 0.21.5 need this. When a later one limits them itself, remove this directory and the
`[patch.crates-io]` entry in the main `Cargo.toml`.
