//! Bots led from stdin: `NAME join`, `NAME verb args ; verb args ; ...` (one line is sent in one go).
use pumpkin_bot_client::{CHUNKS_PER_TICK, HeadlessBot, accept_teleport, send_framed_packet};
use pumpkin_data::{entity::EntityType, packet::CURRENT_MC_VERSION as V};
use pumpkin_protocol::{
    ServerPacket,
    codec::{item_stack_seralizer::OptionalItemStackHash, var_int::VarInt},
    java::{
        client::play::*,
        server::play::*,
    },
    packet::MultiVersionJavaPacket,
    ser::NetworkReadExt,
};
use pumpkin_util::math::{position::BlockPos, vector3::Vector3};
use std::{collections::HashMap, io::BufRead, net::SocketAddr, pin::pin, time::Duration};
use tokio::sync::mpsc;

type R = Result<(), String>;

async fn play(address: SocketAddr, name: String, mut lines: mpsc::UnboundedReceiver<String>) -> R {
    let bot = HeadlessBot::connect_and_join(address, &name, 4).await?;
    println!("{name} joined");
    let HeadlessBot { mut reader, mut writer, mut position, mut yaw, mut pitch, .. } = bot;
    let mut respawning = false;
    let mut window = 0;
    let mut other = 0;
    let mut others: Vec<i32> = Vec::new();
    let mut strike = 0usize;
    let mut dead = false;
    let mut falling = 0u32;
    let mut ticks = tokio::time::interval(Duration::from_millis(50));
    let mut n = 0u32;
    macro_rules! send { ($p:expr) => { send_framed_packet(&mut writer, &$p).await? }; }
    loop {
        let mut read = pin!(reader.get_raw_packet());
        let packet = loop {
            tokio::select! {
                line = lines.recv() => {
                    let Some(line) = line else { return Ok(()) };
                    for part in line.split(" ; ") {
                        let words: Vec<&str> = part.split(' ').collect();
                        let int = |i: usize| words[i].parse::<i32>().unwrap();
                        match words[0] {
                            "cmd" => send!(SChatCommand { command: &part[4..] }),
                            "strike" if !others.is_empty() => { strike += 1; send!(SAttack { entity_id: VarInt(others[strike % others.len()]) }) }
                            "strike" => {}
                            "attack" => send!(SAttack { entity_id: VarInt(other) }),
                            "respawn" => send!(SClientCommand::new(VarInt(SClientCommand::PERFORM_RESPAWN))),
                            "close" => { send!(SCloseContainer { window_id: VarInt(window) }); window = 0 }
                            "open" => send!(SUseItemOn {
                                hand: VarInt(0), position: BlockPos::new(int(1), int(2), int(3)), face: VarInt(1),
                                cursor_pos: Vector3::new(0.5, 1.0, 0.5), inside_block: false, is_against_world_border: false, sequence: VarInt(1),
                            }),
                            "click" => send!(SClickSlot {
                                sync_id: VarInt(window), revision: VarInt(0), slot: int(1) as i16, button: int(2) as i8,
                                mode: SlotActionType::try_from(int(3)).unwrap(), length_of_array: VarInt(0),
                                array_of_changed_slots: vec![], carried_item: OptionalItemStackHash(None),
                            }),
                            "use" => send!(SUseItem { hand: VarInt(int(1)), sequence: VarInt(2), yaw: 0.0, pitch: -80.0 }),
                            "hold" => send!(SSetHeldItem { slot: int(1) as i16 }),
                            "dig" => for status in [0, 2] { send!(SPlayerAction { status: VarInt(status), position: BlockPos::new(int(1), int(2), int(3)), face: 1, sequence: VarInt(1) }) },
                            "rename" => send!(SRenameItem { item_name: words[1] }),
                            "button" => send!(SContainerButtonClick { window_id: VarInt(window), button_id: VarInt(int(1)) }),
                            "swing" => send!(SSwingArm { hand: VarInt(0) }),
                            "fall" => falling = int(1) as u32,
                            "drop" => { println!("{name} dropped"); return Ok(()) }
                            other => println!("unknown {other}"),
                        }
                    }
                }
                packet = &mut read => break packet,
                _ = ticks.tick() => {
                    n += 1;
                    if falling > 0 {
                        falling -= 1;
                        position.y -= 1.0;
                        send!(SPlayerPosition { position, collision: u8::from(falling == 0) });
                    } else if n % 20 == 0 {
                        send!(SPlayerPosition { position, collision: 1 });
                    }
                    send!(SClientTickEnd);
                }
            }
        };
        let packet = packet.map_err(|e| format!("lost: {e}"))?;
        let mut payload = &packet.payload[..];
        let id = packet.id;
        if id == CKeepAlive::to_id(V) {
            let CKeepAlive { keep_alive_id } = CKeepAlive::read(&mut payload, &V).map_err(|e| e.to_string())?;
            send!(SKeepAlive { keep_alive_id });
        } else if id == CPlayPing::to_id(V) {
            let id = payload.get_i32_be().map_err(|e| e.to_string())?;
            send!(SPlayPong { id });
        } else if id == CChunkBatchEnd::to_id(V) {
            send!(SChunkBatch { chunks_per_tick: CHUNKS_PER_TICK });
        } else if id == CPlayerPosition::to_id(V) {
            falling = 0;
            accept_teleport(&mut writer, payload, &mut position, &mut yaw, &mut pitch).await?;
            if std::mem::take(&mut respawning) { send!(SPlayerLoaded); println!("{name} respawned"); }
        } else if id == CSetHealth::to_id(V) {
            let health = CSetHealth::read(&mut payload, &V).map_err(|e| e.to_string())?;
            if health.health <= 0.0 && !dead { println!("{name} died"); }
            dead = health.health <= 0.0;
        } else if id == CRespawn::to_id(V) {
            respawning = true; window = 0;
        } else if id == COpenScreen::to_id(V) {
            window = payload.get_var_int().map_err(|e| e.to_string())?.0;
            println!("{name} opened {window}");
        } else if id == CSpawnEntity::to_id(V) {
            let spawned = CSpawnEntity::read_packet_data(&mut payload, &V).map_err(|e| e.to_string())?;
            if spawned.r#type.0 == i32::from(EntityType::PLAYER.id) { other = spawned.entity_id.0; if !others.contains(&other) { others.push(other); } println!("{name} sees {other}"); }
        } else if id == CPlayDisconnect::to_id(V) {
            return Err("kicked".into());
        }
    }
}

#[tokio::main]
async fn main() {
    let address: SocketAddr = std::env::args().nth(1).unwrap().parse().unwrap();
    let (lines, mut all) = mpsc::unbounded_channel();
    std::thread::spawn(move || for line in std::io::stdin().lock().lines().map_while(Result::ok) { let _ = lines.send(line); });
    let mut bots: HashMap<String, mpsc::UnboundedSender<String>> = HashMap::new();
    while let Some(line) = all.recv().await {
        let (name, rest) = line.split_once(' ').unwrap();
        if rest == "join" {
            let (send, receive) = mpsc::unbounded_channel();
            bots.insert(name.into(), send);
            let name = name.to_string();
            tokio::spawn(async move { if let Err(e) = play(address, name.clone(), receive).await { println!("{name} ERROR {e}") } });
        } else if let Some(bot) = bots.get(name) { let _ = bot.send(rest.into()); }
    }
}
