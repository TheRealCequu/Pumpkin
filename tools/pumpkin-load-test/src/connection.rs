use std::{
    io,
    net::SocketAddr,
    pin::{Pin, pin},
    task::{Context, Poll, Waker, ready},
};

use pumpkin_bot_client::{HeadlessBot, ReadHalf, accept_teleport};
use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_protocol::{
    ClientPacket,
    codec::var_int::VarInt,
    java::{packet_decoder::DecryptionReader, packet_encoder::TCPNetworkEncoder},
    packet::MultiVersionJavaPacket,
};
use pumpkin_util::math::vector3::Vector3;
use tokio::{
    io::{AsyncRead, AsyncWriteExt, BufReader, BufWriter, ReadBuf},
    net::TcpStream,
};

use crate::packet_filter::PacketFilter;

/// The bots only send packets that are smaller.
const SEND_THRESHOLD: usize = 256;
const COMPRESSION_LEVEL: u32 = 1;
/// A packet that is empty with compression, and without has one byte of payload.
const PROBE: &[u8] = &[2, 0, 0];

#[derive(Clone, Copy)]
pub struct Pose {
    pub position: Vector3<f64>,
    pub yaw: f32,
    pub pitch: f32,
}

/// The connection of a player who has joined.
pub struct Connection {
    stream: TcpStream,
    compression: bool,
    outgoing: Vec<u8>,
    pub received: u64,
    pub sent: u64,
}

impl Connection {
    /// Logs in with the normal client and takes over its socket. Also returns what the server had
    /// already sent after the login.
    pub async fn join(
        address: SocketAddr,
        name: &str,
        view_distance: i8,
    ) -> Result<(Self, Pose, Vec<u8>), String> {
        let lost = |err: io::Error| format!("Connection lost: {err}");
        let stream = TcpStream::connect(address)
            .await
            .map_err(|err| format!("Can't connect: {err}"))?;
        stream.set_nodelay(true).map_err(lost)?;
        let stream = stream.into_std().map_err(lost)?;
        let taken_over = stream.try_clone().map_err(lost)?;
        let (read_half, write_half) = tokio::io::split(TcpStream::from_std(stream).map_err(lost)?);
        let mut client = HeadlessBot::join(
            Box::new(read_half),
            Box::new(write_half),
            address.port(),
            name,
            view_distance,
        )
        .await?;

        let pose = Pose {
            position: client.position,
            yaw: client.yaw,
            pitch: client.pitch,
        };
        let probe = BufReader::new(Box::new(PROBE) as ReadHalf);
        let Some(reader) = client.reader.reader_mut() else {
            return Err("The client has no reader".to_owned());
        };
        let reader = std::mem::replace(reader, DecryptionReader::None(probe));
        let compression = client.next_packet().await?.payload.is_empty();
        let DecryptionReader::None(reader) = reader else {
            return Err("The server encrypts, it has to run in offline mode".to_owned());
        };
        let stream = TcpStream::from_std(taken_over).map_err(lost)?;
        let connection = Self::new(stream, compression);
        Ok((connection, pose, reader.buffer().to_vec()))
    }

    pub const fn new(stream: TcpStream, compression: bool) -> Self {
        Self {
            stream,
            compression,
            outgoing: Vec::new(),
            received: 0,
            sent: 0,
        }
    }

    pub fn filter(&self, wanted: &[i32]) -> PacketFilter {
        PacketFilter::new(self.compression, wanted)
    }

    /// The packet goes out with the next [`Self::flush`], together with the others.
    pub fn queue<P: ClientPacket + MultiVersionJavaPacket>(
        &mut self,
        packet: &P,
    ) -> Result<(), String> {
        let id = P::to_id(CURRENT_MC_VERSION);
        let mut body = Vec::with_capacity(64);
        if self.compression {
            body.push(0);
        }
        VarInt(id)
            .encode(&mut body)
            .and_then(|()| packet.write_packet_data(&mut body, &CURRENT_MC_VERSION))
            .and_then(|()| VarInt(body.len() as i32).encode(&mut self.outgoing))
            .map_err(|err| format!("Failed to serialize packet {id}: {err}"))?;
        self.outgoing.append(&mut body);
        Ok(())
    }

    pub async fn flush(&mut self) -> Result<(), String> {
        if self.outgoing.is_empty() {
            return Ok(());
        }
        self.stream
            .write_all(&self.outgoing)
            .await
            .map_err(|err| format!("Connection lost: {err}"))?;
        self.sent += self.outgoing.len() as u64;
        self.outgoing.clear();
        Ok(())
    }

    pub fn accept_teleport(&mut self, payload: &[u8], pose: &mut Pose) -> Result<(), String> {
        let mut encoder = TCPNetworkEncoder::new(BufWriter::new(&mut self.outgoing));
        if self.compression {
            encoder.set_compression((SEND_THRESHOLD, COMPRESSION_LEVEL));
        }
        let accepted = pin!(accept_teleport(
            &mut encoder,
            payload,
            &mut pose.position,
            &mut pose.yaw,
            &mut pose.pitch,
        ));
        // Writing to memory never waits.
        match accepted.poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(result) => result,
            Poll::Pending => Err("The answer to a teleport was not written".to_owned()),
        }
    }

    pub fn poll_receive(
        &mut self,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<Result<(), String>> {
        if let Err(err) = ready!(Pin::new(&mut self.stream).poll_read(context, buffer)) {
            return Poll::Ready(Err(format!("Connection lost: {err}")));
        }
        if buffer.filled().is_empty() {
            return Poll::Ready(Err("The server closed the connection".to_owned()));
        }
        self.received += buffer.filled().len() as u64;
        Poll::Ready(Ok(()))
    }
}
