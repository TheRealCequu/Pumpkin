//! Random input for everything that a player in the world can send.

use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, PoisonError, atomic::Ordering},
    time::{Duration, Instant},
};

use pumpkin_config::region_threading::RegionThreadingConfig;
use pumpkin_data::{
    Block, BlockStateId, data_component::DataComponent, dimension::Dimension, entity::EntityType,
    item::Item, item_stack::ItemStack, packet::CURRENT_MC_VERSION,
};
use pumpkin_inventory::{Inventory, screen_handler::ScreenHandler};
use pumpkin_protocol::{
    RawPacket, codec::var_int::VarInt, java::server::play::*, packet::MultiVersionJavaPacket,
    ser::NetworkWriteExt,
};
use pumpkin_util::{
    GameMode, PermissionLvl,
    math::{position::BlockPos, vector2::Vector2, vector3::Vector3},
};
use pumpkin_world::{chunk::ChunkData, world::BlockFlags};
use rand::{RngExt, SeedableRng, rngs::StdRng};
use uuid::Uuid;

use super::{Client, LIMIT, TestResult, take_panics, watch_panics};
use crate::{
    command::node::{
        attached::NodeId,
        dispatcher::CommandDispatcher,
        tree::{ROOT_NODE_ID, Tree},
    },
    entity::{EntityBase, ai::test_support, player::Player, r#type::from_type},
    server::{Server, ticker::Ticker},
    world::World,
};

/// What a play packet holds, one letter per field, see [`Input::field`].
fn play_packets() -> Vec<(i32, &'static str)> {
    macro_rules! packets {
        ($($packet:ident $fields:literal,)*) => {
            vec![$(($packet::to_id(CURRENT_MC_VERSION), $fields),)*]
        };
    }
    packets![
        SAttack "e", SBlockEntityTagQuery "vP", SBundleItemSelected "vv", SChangeDifficulty "3",
        SChangeGameMode "3", SChatAck "v", SChatAck "0", SChatCommand "S", SChatCommandSigned "Sll0vbbbb",
        SCookieResponse "Sc", SConfigurationAcknowledged "", SCustomClickAction "ST", SChatMessage "Sll0vbbbb", SChatMessage "Sll000000",
        SChunkBatch "f", SClickSlot "Ivhb60x", SClickSlot "Ivhb61hxx", SClientCommand "2",
        SClientInformationPlay "Sb2Bb1BB2", SClientTickEnd "", SCommandSuggestion "vS",
        SConfirmTeleport "vdddff", SContainerButtonClick "Iv", SContainerSlotStateChanged "vIB",
        SCustomPayload "SR", SDebugSampleSubscription "v", SDebugSubscriptionRequest "v",
        SEditBook "vps", SEntityTagQuery "ve", SInteract "e10B", SInteract "e1VB", SJigsawGenerate "PvB",
        SLockDifficulty "B", SMoveVehicle "dydffB", SPaddleBoat "BB", SPickItemFromBlock "PB",
        SPickItemFromEntity "eB", SPlaceRecipe "IvB", SPlayPingRequest "l", SPlayPong "i",
        SPlayResourcePack "Uv", SPlayerAbilities "b", SPlayerAction "7P5v",
        SPlayerCommand "e6v", SPlayerInput "b", SPlayerLoaded "", SPlayerPosition "dydb",
        SPlayerPositionRotation "dydffb", SPlayerRotation "ffb", SPlayerSession "UlCC",
        SRecipeBookChangeSettings "vBB", SRecipeBookSeenRecipe "v", SRenameItem "S",
        SSeenAdvancement "0S", SSeenAdvancement "1", SSelectTrade "v", SSetBeacon "oo", SSetCommandBlock "PSvb",
        SSetCommandMinecart "eSB", SSetCreativeSlot "hK", SSetGameRule "g", SSetHeldItem "09", SSetHeldItem "09", SSetHeldItem "h",
        SSetJigsawBlock "PSSSSSvv", SSetPlayerGround "b", SSetStructureBlock "PvvSbbbbbbvvSfLb",
        SSetTestBlock "P3S", SSpectateEntity "e", SSwingArm "", STeleportToEntity "U",
        STestInstanceBlockAction "P6svvvvB2t", SUpdateSign "PSSSSv", SUseItem "1vff",
        SUseItemOn "1P5fffBBv", SUseItemOn "1P5fffBBv", SUseItemOn "1P5fffBBv", SCloseContainer "I",
    ]
}

/// What a client can send before it is in a world, and where: 0 anywhere, 1 for the status, 2 for
/// the login, 3 for the configuration.
fn early_packets(state: i32) -> Vec<(i32, &'static str)> {
    use pumpkin_protocol::java::server::{config, login, status};
    macro_rules! packets {
        ($($packet:path, $fields:literal;)*) => {
            vec![$((<$packet>::to_id(CURRENT_MC_VERSION), $fields),)*]
        };
    }
    match state {
        1 => packets![status::SStatusRequest, ""; status::SStatusPingRequest, "l";],
        2 => packets![
            login::SLoginStart, "SU"; login::SEncryptionResponse, "CC"; login::SOptionsApplied, "";
            login::SLoginPluginResponse, "vBR"; login::SLoginCookieResponse, "Sc";
            login::SLoginAcknowledged, "";
        ],
        _ => packets![
            config::SClientInformationConfig, "Sb2Bb1BB2"; config::SPluginMessage, "SR";
            config::SAcknowledgeFinishConfig, ""; config::SKnownPacks, "1SSS";
            config::SKeepAlive, "l"; config::SConfigResourcePack, "U7";
            config::SConfigCookieResponse, "Sc"; config::SConfigPong, "i";
            config::SCustomClickAction, "ST"; config::SAcceptCodeOfConduct, "";
        ],
    }
}

/// Random input, mostly close enough to the real thing to get past the decoder.
struct Input {
    random: StdRng,
    container: u8,
    entities: Vec<i32>,
}

impl Input {
    const TEXTS: [&'static str; 12] = [
        "",
        "true",
        "1",
        "a",
        "ä",
        "§k\u{1F600}",
        "minecraft:stone",
        "@e[limit=1]",
        "\0\n\r",
        "../../../etc",
        "{\"text\":\"\u{10FFFF}\"}",
        "-9223372036854775808",
    ];

    fn chance(&mut self, percent: u32) -> bool {
        self.random.random_range(0..100) < percent
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.random.random_range(0..from.len())]
    }

    fn int(&mut self) -> i32 {
        if self.chance(85) {
            self.random.random_range(-1..12)
        } else if self.chance(50) {
            self.random.random_range(-300..3000)
        } else {
            self.pick(&[
                i32::MIN,
                i32::MAX,
                -2,
                127,
                128,
                255,
                256,
                32767,
                65535,
                1 << 24,
            ])
        }
    }

    fn number(&mut self) -> f64 {
        const ODD: [f64; 14] = [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MAX,
            f64::MIN,
            f64::MIN_POSITIVE,
            -0.0,
            3.0e7,
            -3.0e7,
            2_147_483_648.0,
            -2_147_483_649.0,
            1.0e19,
            319.99,
            -64.01,
        ];
        if self.chance(90) {
            self.random.random_range(-6.0..6.0)
        } else {
            self.pick(&ODD)
        }
    }

    fn text(&mut self) -> String {
        let mut text = String::new();
        for _ in 0..self.random.random_range(0..4) {
            text.push_str(self.pick(&Self::TEXTS));
        }
        if self.chance(2) {
            text = "ä".repeat(self.random.random_range(1..20_000));
        }
        text
    }

    fn position(&mut self) -> i64 {
        let (x, y, z) = if self.chance(93) {
            (
                self.random.random_range(-6..7),
                self.random.random_range(62..68),
                self.random.random_range(-6..7),
            )
        } else {
            (
                self.pick(&[0, 30_000_000, -30_000_000, 33_554_431, -33_554_432]),
                self.pick(&[-2048, -65, -64, 319, 320, 2047]),
                self.pick(&[0, 30_000_000, -30_000_000, 33_554_431, -33_554_432]),
            )
        };
        ((x & 0x3FF_FFFF) << 38) | ((z & 0x3FF_FFFF) << 12) | (y & 0xFFF)
    }

    fn var_int(out: &mut Vec<u8>, value: i32) {
        out.write_var_int(&VarInt(value)).unwrap();
    }

    /// Tags as a text component has them, and all others.
    fn tag(&mut self, kind: u8, depth: u32, out: &mut Vec<u8>) {
        let count: i32 = self.random.random_range(0..if depth > 3 { 1 } else { 4 });
        match kind {
            1..=6 => {
                for _ in 0..[1, 2, 4, 8, 4, 8][usize::from(kind) - 1] {
                    out.push(self.random.random());
                }
            }
            7 | 11 | 12 => {
                out.extend_from_slice(&count.to_be_bytes());
                for _ in 0..count * [1, 4, 8][usize::from(kind.saturating_sub(10))] {
                    out.push(self.random.random());
                }
            }
            8 => {
                let text = self.pick(&Self::TEXTS).replace('\0', "");
                out.extend_from_slice(&(text.len() as u16).to_be_bytes());
                out.extend_from_slice(text.as_bytes());
            }
            9 => {
                let kind = self.pick(&[8, 10, 10, 3, 9]);
                out.push(kind);
                out.extend_from_slice(&count.to_be_bytes());
                for _ in 0..count {
                    self.tag(kind, depth + 1, out);
                }
            }
            _ => {
                const NAMES: [&str; 19] = [
                    "text",
                    "translate",
                    "with",
                    "extra",
                    "color",
                    "nbt",
                    "keybind",
                    "selector",
                    "score",
                    "hover_event",
                    "click_event",
                    "action",
                    "value",
                    "id",
                    "Items",
                    "Slot",
                    "count",
                    "components",
                    "Pos",
                ];
                for _ in 0..count {
                    let name = self.pick(&NAMES);
                    let kind = self.pick(&[1, 3, 6, 8, 8, 8, 9, 9, 10, 10, 11, 12]);
                    out.push(kind);
                    out.extend_from_slice(&(name.len() as u16).to_be_bytes());
                    out.extend_from_slice(name.as_bytes());
                    self.tag(kind, depth + 1, out);
                }
                out.push(0);
            }
        }
    }

    /// The inside of a compound that is a text component.
    fn text_component(&mut self, depth: u32, out: &mut Vec<u8>) {
        const KINDS: [(u8, &str); 6] = [
            (8, "text"),
            (8, "translate"),
            (8, "keybind"),
            (8, "color"),
            (9, "extra"),
            (9, "with"),
        ];
        let first = self.random.random_range(0..3);
        let more = self.random.random_range(3..6);
        let last = if depth < 6 { more } else { 3 };
        for (kind, name) in [KINDS[first], KINDS[last]] {
            out.push(kind);
            out.extend_from_slice(&(name.len() as u16).to_be_bytes());
            out.extend_from_slice(name.as_bytes());
            let value = match name {
                "color" => self.pick(&["red", "#12abEF", "#ä2345"]),
                "translate" => self.pick(&[
                    "%1$s%1$s",
                    "%s %2$s%%",
                    "chat.type.text",
                    "%",
                    "%1$",
                    "ä%9$s",
                ]),
                "extra" | "with" => {
                    let count: i32 = self.random.random_range(1..4);
                    out.push(10);
                    out.extend_from_slice(&count.to_be_bytes());
                    for _ in 0..count {
                        self.text_component(depth + 1, out);
                    }
                    continue;
                }
                _ => self.pick(&Self::TEXTS[1..5]),
            };
            out.extend_from_slice(&(value.len() as u16).to_be_bytes());
            out.extend_from_slice(value.as_bytes());
        }
        out.push(0);
    }

    fn component(&mut self) -> (DataComponent, &'static str) {
        use DataComponent as C;
        self.pick(&[
            (C::CustomData, "n"),
            (C::MaxStackSize, "v"),
            (C::MaxDamage, "v"),
            (C::Damage, "v"),
            (C::RepairCost, "v"),
            (C::CustomName, "t"),
            (C::ItemName, "t"),
            (C::ItemModel, "S"),
            (C::Lore, "1t"),
            (C::Enchantments, "19v"),
            (C::Food, "vfB"),
            (C::Consumable, "f600B0"),
            (C::DyedColor, "i"),
            (C::MapId, "v"),
            (C::PotionContents, "o0"),
            (C::WritableBookContent, "1S0"),
            (C::WrittenBookContent, "S0S31t0B"),
            (C::BlockEntityData, "9n"),
            (C::EntityData, "9n"),
            (C::FireworkExplosion, "41i1iBB"),
            (C::Fireworks, "v141i1iBB"),
            (C::Container, "21k"),
            (C::BundleContents, "1k"),
            (C::ChargedProjectiles, "1k"),
            (C::Bees, "19nvv"),
        ])
    }

    /// An item inside of another one, whose components have no length.
    fn nested_item(&mut self, depth: u32, out: &mut Vec<u8>) {
        let item = self.random.random_range(1..1600);
        Self::var_int(out, item);
        let count = self.pick(&[1, 1, 64, 99, 127]);
        Self::var_int(out, count);
        let components = i32::from(depth < 40 && self.chance(80));
        Self::var_int(out, components);
        Self::var_int(out, 0);
        if components == 1 {
            if self.chance(60) {
                Self::var_int(out, i32::from(DataComponent::BundleContents.to_id()));
                Self::var_int(out, 1);
                self.nested_item(depth + 1, out);
            } else {
                let (component, fields) = self.component();
                Self::var_int(out, i32::from(component.to_id()));
                self.fields(fields, out);
            }
        }
    }

    fn fields(&mut self, fields: &str, out: &mut Vec<u8>) {
        for field in fields.chars() {
            self.field(field, out);
        }
    }

    /// The untrusted item of the creative inventory, with components a client made up.
    fn item(&mut self, out: &mut Vec<u8>) {
        let count = self.pick(&[0, 1, 1, 1, 1, 1, 64, 64, 64, 99, 99, 127, 255, -1]);
        Self::var_int(out, count);
        if count == 0 {
            return;
        }
        let item = self.random.random_range(0..1600);
        Self::var_int(out, item);
        let components = self.random.random_range(0..3);
        Self::var_int(out, components);
        let removed = self.random.random_range(0..2);
        Self::var_int(out, removed);
        for _ in 0..components {
            let mut data = Vec::new();
            if self.chance(80) {
                let (component, fields) = self.component();
                Self::var_int(out, i32::from(component.to_id()));
                self.fields(fields, &mut data);
            } else {
                let component = self.random.random_range(0..123);
                Self::var_int(out, component);
                for _ in 0..self.random.random_range(0..4) {
                    let field = self.pick(b"vvBbfSoRt");
                    self.field(char::from(field), &mut data);
                }
            }
            Self::var_int(out, data.len() as i32);
            out.extend_from_slice(&data);
        }
        for _ in 0..removed {
            let component = self.random.random_range(0..123);
            Self::var_int(out, component);
        }
    }

    #[expect(clippy::too_many_lines, reason = "one arm per letter")]
    fn field(&mut self, field: char, out: &mut Vec<u8>) {
        match field {
            'v' => {
                let value = self.int();
                Self::var_int(out, value);
            }
            'e' => {
                let value = if self.chance(80) && !self.entities.is_empty() {
                    let entities = std::mem::take(&mut self.entities);
                    let entity = self.pick(&entities);
                    self.entities = entities;
                    entity
                } else {
                    self.int()
                };
                Self::var_int(out, value);
            }
            'I' => {
                let value = if self.chance(80) {
                    i32::from(self.container)
                } else {
                    self.int()
                };
                Self::var_int(out, value);
            }
            'B' => out.push(u8::from(self.chance(50))),
            // A fixed 0 or 1, or a choice up to the digit.
            '0'..='9' => {
                let last = field as i32 - '0' as i32;
                let value = if last < 2 {
                    last
                } else if self.chance(98) {
                    self.random.random_range(0..=last)
                } else {
                    self.int()
                };
                Self::var_int(out, value);
            }
            'i' => {
                let value = self.int();
                out.extend_from_slice(&value.to_be_bytes());
            }
            'o' | 's' | 'c' => {
                let some = self.chance(60);
                out.push(u8::from(some));
                if some {
                    self.field(
                        match field {
                            'o' => 'v',
                            's' => 'S',
                            _ => 'C',
                        },
                        out,
                    );
                }
            }
            'C' => {
                let mut data = Vec::new();
                self.field('R', &mut data);
                Self::var_int(out, data.len() as i32);
                out.extend_from_slice(&data);
            }
            // Pages, game rules, a text component, a compound and a tag with its length.
            'p' | 'g' => {
                let count = self.random.random_range(0..4);
                Self::var_int(out, count);
                for _ in 0..count {
                    if field == 'g' {
                        let rule = self.random.random_range(0..60);
                        Self::var_int(out, rule);
                    }
                    self.field('S', out);
                }
            }
            't' if self.chance(75) => {
                out.push(10);
                self.text_component(0, out);
            }
            't' => {
                let kind = self.pick(&[8, 10, 10, 10, 9]);
                out.push(kind);
                self.tag(kind, 0, out);
            }
            'n' => {
                out.push(10);
                self.tag(10, 0, out);
            }
            'T' => {
                let mut data = Vec::new();
                self.field('t', &mut data);
                Self::var_int(out, data.len() as i32);
                out.extend_from_slice(&data);
            }
            'V' => {
                let position = self.random.random::<[u8; 6]>();
                out.push(position[0] & !4);
                out.extend_from_slice(&position[1..]);
            }
            'k' => self.nested_item(0, out),
            'y' => {
                let y = if self.chance(90) {
                    self.random.random_range(63.0..67.0)
                } else {
                    self.number()
                };
                out.extend_from_slice(&y.to_be_bytes());
            }
            'b' => {
                let value = if self.chance(70) {
                    self.int() as u8
                } else {
                    self.random.random()
                };
                out.push(value);
            }
            'h' => {
                let value = if self.chance(80) {
                    self.random.random_range(-1..64)
                } else {
                    self.pick(&[i16::MIN, i16::MAX, -999, -2, 127, 128, 255])
                };
                out.extend_from_slice(&value.to_be_bytes());
            }
            'f' => out.extend_from_slice(&(self.number() as f32).to_be_bytes()),
            'd' => {
                let value = self.number();
                out.extend_from_slice(&value.to_be_bytes());
            }
            'l' => {
                let value = self.pick(&[0, 1, -1, i64::MIN, i64::MAX]);
                out.extend_from_slice(&value.to_be_bytes());
            }
            'L' => out.push(self.random.random_range(0..128)),
            'P' => out.extend_from_slice(&self.position().to_be_bytes()),
            'U' => out.extend_from_slice(&self.random.random::<[u8; 16]>()),
            'S' => {
                let text = self.text();
                let length = if self.chance(97) {
                    text.len() as i32
                } else {
                    self.int()
                };
                Self::var_int(out, length);
                out.extend_from_slice(text.as_bytes());
            }
            'K' => self.item(out),
            // The hash of a clicked item.
            'x' => {
                let some = self.chance(50);
                out.push(u8::from(some));
                if some {
                    for _ in 0..2 {
                        let value = self.int();
                        Self::var_int(out, value);
                    }
                    out.extend_from_slice(&[0, 0]);
                }
            }
            _ => {
                for _ in 0..self.random.random_range(0..24) {
                    out.push(self.random.random());
                }
            }
        }
    }

    fn packet(&mut self, packets: &[(i32, &'static str)]) -> RawPacket {
        let (id, fields) = self.pick(packets);
        let mut payload = Vec::new();
        let garbage = self.chance(1);
        self.fields(if garbage { "RRR" } else { fields }, &mut payload);
        if self.chance(1) && !payload.is_empty() {
            let end = self.random.random_range(0..payload.len());
            payload.truncate(end);
        }
        if self.chance(1) && !payload.is_empty() {
            let at = self.random.random_range(0..payload.len());
            payload[at] = self.random.random();
        }
        RawPacket {
            id,
            payload: payload.into(),
        }
    }
}

const PACKETS_PER_TICK: usize = 60;
const TOO_LONG: Duration = Duration::from_secs(2);
/// A tick also generates structures for the spawning, seconds of work on a busy machine.
const TICK_TOO_LONG: Duration = Duration::from_secs(15);

/// Seconds of a random test. More with `ROBUSTNESS_SECONDS`, from another `ROBUSTNESS_SEED`.
fn random_input() -> (Duration, Input) {
    let number = |name| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
    };
    let input = Input {
        random: StdRng::seed_from_u64(number("ROBUSTNESS_SEED").unwrap_or(26)),
        container: 0,
        entities: Vec::new(),
    };
    (
        Duration::from_secs(number("ROBUSTNESS_SECONDS").unwrap_or(4)),
        input,
    )
}

/// A room of everything that has a screen or reacts to a click.
fn furnish(world: &Arc<World>, input: &mut Input, chunk_x: i32) {
    for x in chunk_x - 1..=chunk_x + 1 {
        for z in -1..=1 {
            let chunk = Vector2::new(x, z);
            if !world.level.loaded_chunks.contains_key(&chunk) {
                world
                    .level
                    .loaded_chunks
                    .insert(chunk, ChunkData::empty_sync(x, z));
            }
        }
    }
    for x in -6..=6 {
        for z in -6..=6 {
            let place = |y| BlockPos::new(chunk_x * 16 + x, y, z);
            let floor = place(63);
            world.set_block_state(&floor, Block::STONE.default_state.id, BlockFlags::empty());
            for y in 64..67 {
                let state = if input.chance(35) && (x, z) != (0, 0) {
                    BlockStateId::new_or_air(input.random.random_range(0..32_000))
                } else {
                    BlockStateId::AIR
                };
                world.set_block_state(&place(y), state, BlockFlags::empty());
            }
        }
    }
}

/// A player of the random test. What the server sends goes nowhere.
fn random_player(
    server: &Arc<Server>,
    world: &Arc<World>,
    input: &mut Input,
) -> TestResult<Arc<Player>> {
    let (player, mut peer) = test_support::java_sound_recipient(server, world, "Random")?;
    tokio::spawn(async move { tokio::io::copy(&mut peer, &mut tokio::io::sink()).await });
    player.client_loaded.store(true, Ordering::Relaxed);
    let mode = input.pick(&[GameMode::Survival, GameMode::Creative, GameMode::Creative]);
    player.set_gamemode(mode);
    if input.chance(50) {
        player.permission_lvl.store(PermissionLvl::Four);
    }
    Ok(player)
}

/// Gives the player random items and puts them back into the middle of the room.
fn equip(player: &Player, input: &mut Input) {
    for slot in 0..36 {
        let item = Item::from_id(input.random.random_range(0..1600)).unwrap_or(&Item::AIR);
        let count = input.random.random_range(1..65);
        player
            .inventory()
            .set_stack(slot, ItemStack::new(count, item));
    }
    player.get_entity().set_pos(Vector3::new(0.5, 64.0, 0.5));
    *player
        .awaiting_teleport
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = None;
}

fn describe(packet: &RawPacket) -> String {
    format!("{:#x} {:02x?}", packet.id, &packet.payload[..])
}

#[expect(clippy::print_stderr, reason = "says how much a long run tried")]
fn report(tried: &str) {
    eprintln!("{tried}");
}

/// What went wrong, with the first input that caused it.
#[derive(Debug, Default)]
struct Found(BTreeMap<String, String>);

impl Found {
    fn add(&mut self, problem: String, input: String) {
        if let Entry::Vacant(entry) = self.0.entry(problem) {
            // A long run can still get stuck.
            report(&format!("{}\n  {input}", entry.key()));
            entry.insert(input);
        }
    }
}

/// Sends packets that no client would send, and ticks the world they leave behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[expect(clippy::too_many_lines, reason = "one loop over the state of a player")]
async fn random_play_packets_do_no_harm() -> TestResult {
    watch_panics();
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let packets = play_packets();
    let (duration, mut input) = random_input();
    let mut found = Found::default();
    furnish(&world, &mut input, 0);
    let mut player = Some(random_player(&server, &world, &mut input)?);
    // The first one around a player loads much that stays.
    tokio::task::block_in_place(|| server.tick());
    let start = Instant::now();
    let mut round = 0;
    let mut handled = 0;
    let mut kicks = BTreeMap::<i32, usize>::new();
    let mut kinds = BTreeMap::<i32, usize>::new();
    let mut left = Vec::new();
    while handled < 3000 || start.elapsed() < duration {
        if round % 40 == 0 {
            furnish(&world, &mut input, 0);
            for _ in 0..3 {
                let kind = input.pick(EntityType::ALL);
                if kind != &EntityType::PLAYER && world.entities.load().len() < 60 {
                    let position = Vector3::new(input.number(), 65.0, 1.5);
                    if position.x.abs() < 7.0 {
                        let entity = from_type(kind, position, &world, Uuid::new_v4());
                        world.spawn_entity(entity);
                    }
                }
            }
        }
        round += 1;
        if round % 1000 == 0 {
            report(&format!("{round} ticks"));
        }
        let mut sent = Vec::new();
        for step in 0..PACKETS_PER_TICK {
            let new = player.is_none();
            let current = match player.take() {
                Some(player) => player,
                None => random_player(&server, &world, &mut input)?,
            };
            if new || step == 0 || input.chance(5) {
                equip(&current, &mut input);
            }
            input.container = current
                .current_screen_handler
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .sync_id();
            input.entities = entity_ids(&world, &current);

            let packet = input.packet(&packets);
            let id = packet.id;
            let described = describe(&packet);
            assert!(current.queue_inbound(packet));
            let before = Instant::now();
            tokio::task::block_in_place(|| {
                let _claim = current.get_entity().claim_tick();
                current.process_inbound_packets(|_| true);
            });
            if before.elapsed() > TOO_LONG {
                found.add(
                    format!("slow {described}"),
                    format!("{:?}", before.elapsed()),
                );
            }
            for panic in take_panics() {
                found.add(panic, described.clone());
            }
            handled += 1;
            *kinds.entry(id).or_default() += 1;
            sent.push(described);
            if current.client.closed() {
                *kicks.entry(id).or_default() += 1;
                crate::end_session(&server, &current).await;
                left.push((id, Arc::downgrade(&current)));
            } else {
                player = Some(current);
            }
        }
        let before = Instant::now();
        let ticked = catch_unwind(AssertUnwindSafe(|| {
            tokio::task::block_in_place(|| server.tick());
        }));
        if before.elapsed() > TICK_TOO_LONG {
            found.add(
                format!("slow tick {round}"),
                format!("{:?} after {sent:?}", before.elapsed()),
            );
        }
        for panic in take_panics() {
            found.add(panic, format!("tick {round} after {sent:?}"));
        }
        if ticked.is_err()
            && let Some(player) = player.take()
        {
            crate::end_session(&server, &player).await;
        }
    }
    report(&format!(
        "{round} ticks, {handled} packets, connections ended by packet: {kicks:?} of {kinds:?}"
    ));
    assert!(found.0.is_empty(), "{found:#?}");
    left.retain(|(_, player)| player.strong_count() > 0);
    let kept: Vec<_> = left.iter().map(|(id, _)| id).collect();
    assert!(
        kept.len() < 10,
        "players that left are still there: {kept:?}"
    );
    // Or this proved nothing. A few refused in a row say nothing about their kind.
    assert!(kicks.values().sum::<usize>() * 2 < handled, "{kicks:?}");
    for (id, _) in packets {
        let sent = kinds.get(&id).copied().unwrap_or(0);
        let ended = kicks.get(&id).copied().unwrap_or(0);
        assert!(
            sent > 0 && (sent < 200 || ended * 10 < sent * 9),
            "packet {id:#x}: {ended} of {sent} refused"
        );
    }
    server.stop();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn random_packets_to_ticking_regions_do_no_harm() -> TestResult {
    random_packets_to_threads(&[]).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn random_packets_to_a_whole_world_do_no_harm() -> TestResult {
    random_packets_to_threads(&["minecraft:overworld"]).await
}

/// Several players send at once, while the world ticks on threads of its own. Some of them travel,
/// so regions grow together and split while the packets come.
#[expect(
    clippy::too_many_lines,
    reason = "one loop over the state of the players"
)]
async fn random_packets_to_threads(whole_worlds: &[&str]) -> TestResult {
    /// Two of the players share a region.
    const HOMES: [i32; 4] = [0, 0, 200, 400];

    watch_panics();
    let folder = tempfile::tempdir()?;
    let server = test_support::server_with(&folder, |config| {
        config.region_threading = RegionThreadingConfig {
            enabled: true,
            threads: 3,
            whole_worlds: whole_worlds.iter().map(ToString::to_string).collect(),
        };
    })
    .await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let packets = play_packets();
    let (duration, mut input) = random_input();
    let mut found = Found::default();
    for home in [0, 200, 400] {
        furnish(&world, &mut input, home);
    }
    server.start_regions()?;
    let ticker = std::thread::spawn({
        let server = server.clone();
        move || Ticker::run(&server)
    });
    let join = |home: i32, input: &mut Input| {
        let player = random_player(&server, &world, input)?;
        equip(&player, input);
        let place = Vector3::new(f64::from(home * 16) + 0.5, 64.0, 0.5);
        player.get_entity().set_pos(place);
        TestResult::Ok(player)
    };
    let mut players = Vec::new();
    for home in HOMES {
        players.push(join(home, &mut input)?);
    }
    let of_home = |home| world.region_at(Vector2::new(home, 0));
    let apart = || {
        let ids = [0, 200, 400].map(|home| of_home(home).id);
        ids[0] != ids[1] && ids[1] != ids[2] && !of_home(400).is_root()
    };
    let start = Instant::now();
    while whole_worlds.is_empty() && !apart() {
        assert!(start.elapsed() < LIMIT, "no regions");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let start = Instant::now();
    let mut travels = 0;
    let mut borders = BTreeSet::new();
    let mut sent = [const { Vec::new() }; HOMES.len()];
    let (mut handled, mut joins) = (0, 0);
    while start.elapsed() < duration {
        for (index, player) in players.iter_mut().enumerate() {
            if player.client.closed() {
                crate::end_session(&server, player).await;
                *player = join(HOMES[index], &mut input)?;
                joins += 1;
            }
            let ticks = player.get_entity().tick_count.load(Ordering::Relaxed);
            sent[index].clear();
            input.entities = entity_ids(&world, player);
            let is_operator = player.permission_lvl.load() == PermissionLvl::Four;
            if is_operator && input.chance(15) {
                // Into a region, next to one, and between two.
                let x = 16 * input.pick(&[0, 200, 400, 12, 100, 385]);
                let mut payload = Vec::new();
                payload.write_string(&format!("tp @s {x}.5 64 0.5"))?;
                let travel = RawPacket {
                    id: SChatCommand::to_id(CURRENT_MC_VERSION),
                    payload: payload.into(),
                };
                assert!(player.queue_inbound(travel));
                travels += 1;
            }
            // Otherwise the server ignores every move after the first forged one.
            *player
                .awaiting_teleport
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
            borders.insert(world.region_at(player.get_entity().chunk_pos.load()).id);
            for _ in 0..PACKETS_PER_TICK {
                let packet = input.packet(&packets);
                sent[index].push(describe(&packet));
                assert!(player.queue_inbound(packet));
                handled += 1;
            }
            // Its region has to go on, whatever the others do.
            let before = Instant::now();
            while player.get_entity().tick_count.load(Ordering::Relaxed) == ticks
                && !player.client.closed()
            {
                if before.elapsed() > LIMIT {
                    found.add(format!("player {index} does not tick"), format!("{sent:?}"));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        for panic in take_panics() {
            found.add(panic, format!("one of {sent:?}"));
        }
        if !found.0.is_empty() && duration < LIMIT {
            break;
        }
    }
    report(&format!(
        "{handled} packets, {joins} more joins, {travels} travels, {} regions",
        borders.len()
    ));
    server.stop();
    let stopped = tokio::task::spawn_blocking(move || ticker.join()).await?;
    assert!(stopped.is_ok() && found.0.is_empty(), "{found:#?}");
    assert!(handled > 500, "only {handled} packets");
    Ok(())
}

fn entity_ids(world: &World, player: &Player) -> Vec<i32> {
    let entities = world.entities.load();
    let mut ids: Vec<_> = entities.iter().map(|e| e.get_entity().entity_id).collect();
    ids.push(player.entity_id());
    ids
}

/// An input that `tree` knows, with the examples of its arguments.
fn random_command(tree: &Tree, start: NodeId, input: &mut Input) -> String {
    let mut node = start;
    let mut words = vec![tree[start].name()];
    while words.len() < 12 && !input.chance(8) {
        let children = tree.get_children(node);
        if children.is_empty() {
            let Some(next) = tree[node].redirect().and_then(|to| tree.resolve(to)) else {
                break;
            };
            if next == ROOT_NODE_ID {
                words.push("say x".into());
                break;
            }
            node = next;
            continue;
        }
        node = input.pick(&children);
        let mut examples = tree[node].examples();
        examples.extend(["@s", "1", "~ ~ ~", "stone"].map(String::from));
        let known = examples.len() - 4;
        let count = if known > 0 && input.chance(85) {
            known
        } else {
            examples.len()
        };
        let example = input.random.random_range(0..count);
        words.push(examples.swap_remove(example));
    }
    words.join(" ")
}

/// Puts characters of several bytes at every position of the commands there are.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn random_commands_do_no_harm() -> TestResult {
    /// They end the server or this test.
    const LEFT_OUT: [&str; 2] = ["stop", "restart"];
    watch_panics();
    let folder = tempfile::tempdir()?;
    // Commands look up names. Port 9 discards, so nobody else hears of this.
    let server = test_support::server_with(&folder, |config| {
        let nobody = || Some("http://127.0.0.1:9/".to_owned());
        let authentication = &mut config.networking.java.authentication;
        authentication.profile_by_name_url = nobody();
        authentication.profile_by_uuid_url = nobody();
        authentication.services_url = nobody();
        authentication.url = nobody();
    })
    .await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let (duration, mut input) = random_input();
    furnish(&world, &mut input, 0);
    let mut found = Found::default();
    let start = Instant::now();
    let (mut executed, mut worked, mut parsed) = (0, 0, 0);
    while start.elapsed() < duration {
        let player = random_player(&server, &world, &mut input)?;
        player.permission_lvl.store(PermissionLvl::Four);
        equip(&player, &mut input);
        let dispatcher = server.command_dispatcher.load_full();
        let mut done = Vec::new();
        for command in dispatcher.tree.get_root_children() {
            if LEFT_OUT.contains(&dispatcher.tree[NodeId(command.0)].name().as_str()) {
                continue;
            }
            let source = player.get_command_source(&server);
            let text = random_command(&dispatcher.tree, NodeId(command.0), &mut input);
            let mut run = |text: &str, execute: bool| {
                let before = Instant::now();
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    tokio::task::block_in_place(|| {
                        parsed += 1;
                        let _ = dispatcher.suggest(text, &source);
                        if execute {
                            executed += 1;
                            if let Err(error) = dispatcher.execute_input(text, &source) {
                                CommandDispatcher::send_error_to_source(&source, error, text);
                            } else {
                                worked += 1;
                                done.push(text.to_owned());
                            }
                        } else {
                            let _ = dispatcher.parse_input(text, &source);
                        }
                    });
                }));
                if before.elapsed() > TOO_LONG {
                    found.add(format!("slow {text}"), format!("{:?}", before.elapsed()));
                }
                for panic in take_panics() {
                    found.add(panic, text.to_owned());
                }
            };
            run(&text, true);
            for at in text.char_indices().map(|(at, _)| at).chain([text.len()]) {
                let mut broken = text.clone();
                broken.insert_str(
                    at,
                    input.pick(&["ä", "\u{130}", "§", "\u{1F600}", "\"", "[", "{"]),
                );
                run(&broken, input.chance(5));
            }
        }
        // What the commands left for later.
        for _ in 0..3 {
            let before = Instant::now();
            let _ = catch_unwind(AssertUnwindSafe(|| {
                tokio::task::block_in_place(|| server.tick());
            }));
            if before.elapsed() > TICK_TOO_LONG {
                found.add(
                    format!("slow tick after {done:?}"),
                    format!("{:?}", before.elapsed()),
                );
            }
            for panic in take_panics() {
                found.add(panic, format!("a tick after {done:?}"));
            }
        }
        crate::end_session(&server, &player).await;
    }
    report(&format!(
        "{parsed} inputs, {executed} executed, {worked} succeeded"
    ));
    assert!(found.0.is_empty(), "{found:#?}");
    assert!(worked > 0);
    server.stop();
    Ok(())
}

/// Bytes that are no frame, or one that lies about its length or its compression.
fn broken_frame(input: &mut Input) -> Vec<u8> {
    let mut content = Vec::new();
    input.field('R', &mut content);
    let mut frame = Vec::new();
    match input.random.random_range(0..3) {
        0 => {
            let length = input.pick(&[-1, 0, 1, 2_097_151, 2_097_152, 268_435_455, i32::MAX]);
            Input::var_int(&mut frame, length);
        }
        1 => {
            let mut inner = Vec::new();
            let length = input.pick(&[-1, 0, 1, 255, 256, 300, 2_097_152, 8_388_608, i32::MAX]);
            Input::var_int(&mut inner, length);
            // The start of every zlib stream.
            inner.extend_from_slice(&[0x78, 0x9c]);
            inner.append(&mut content);
            Input::var_int(&mut frame, inner.len() as i32);
            frame.append(&mut inner);
        }
        _ => {}
    }
    frame.append(&mut content);
    frame
}

/// Connects again and again, and breaks off somewhere on the way into the world.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn random_connections_do_no_harm() -> TestResult {
    watch_panics();
    let folders = (tempfile::tempdir()?, tempfile::tempdir()?);
    let server = |encryption| {
        move |config: &mut pumpkin_config::AdvancedConfiguration| {
            config.networking.java.encryption = encryption;
        }
    };
    let servers = [
        test_support::server_with(&folders.0, server(false)).await?,
        test_support::server_with(&folders.1, server(true)).await?,
    ];
    // The first one loads the world.
    let (client, _) = Client::join(&servers[0], "Random").await?;
    drop((client.read, client.write));
    client.connection.await?;
    let (duration, mut input) = random_input();
    let start = Instant::now();
    let (mut round, mut packets, mut joined) = (0, 0, 0);
    let mut found = Found::default();
    while round < 40 || start.elapsed() < duration {
        round += 1;
        let mut sent = Vec::new();
        // Joining takes much longer than all else.
        let state = if input.chance(3) {
            4
        } else {
            input.random.random_range(0..4)
        };
        let encrypted = usize::from(state < 3 && input.chance(30));
        let server = &servers[encrypted];
        let mut client = match state {
            0 => Client::connect(server)?,
            1 | 2 => Client::start(server, state).await?,
            3 => Client::login(server, "Random").await?,
            _ => {
                joined += 1;
                Client::join(server, "Random").await?.0
            }
        };
        let choices = match state {
            0 => vec![(0, "vSh3"), (0, "vSh3"), (0, "RRR")],
            4 => play_packets(),
            _ => early_packets(state),
        };
        for _ in 0..input.random.random_range(1..30) {
            let broken = input.chance(4);
            let result = if broken {
                let mut frame = broken_frame(&mut input);
                sent.push(format!("broken {frame:02x?}"));
                client
                    .write
                    .write_frame(&mut frame)
                    .await
                    .map_err(Into::into)
            } else {
                let packet = input.packet(&choices);
                sent.push(describe(&packet));
                client.send_raw(packet.id, &packet.payload).await
            };
            packets += 1;
            // The server may have ended the connection.
            if result.is_err() {
                break;
            }
        }
        if input.chance(50) {
            tokio::time::sleep(Duration::from_millis(3)).await;
        }
        let Client {
            read,
            write,
            connection,
        } = client;
        drop((read, write));
        let ended = tokio::time::timeout(Duration::from_secs(20), connection).await;
        if !matches!(ended, Ok(Ok(()))) {
            found.add(format!("{ended:?}"), format!("state {state}, {sent:?}"));
        }
        for panic in take_panics() {
            found.add(panic, format!("state {state}, {sent:?}"));
        }
    }
    report(&format!(
        "{round} connections, {packets} packets, {joined} joined"
    ));
    assert!(found.0.is_empty(), "{found:#?}");
    for server in servers {
        assert_eq!(server.get_all_players().len(), 0);
        server.stop();
    }
    Ok(())
}

/// Items that nobody can craft, or craft something of, without a crafting table.
const COUNTED: [&Item; 8] = [
    &Item::DIAMOND_HELMET,
    &Item::DIAMOND_CHESTPLATE,
    &Item::DIAMOND_LEGGINGS,
    &Item::DIAMOND_BOOTS,
    &Item::DIAMOND_SWORD,
    &Item::SHIELD,
    &Item::NETHER_STAR,
    &Item::HEART_OF_THE_SEA,
];

/// How many of each item in [`COUNTED`] there are, in menus, on cursors and on the ground.
fn count_items(world: &World, players: &[Arc<Player>]) -> [u32; COUNTED.len()] {
    let mut counts = [0; COUNTED.len()];
    let mut count = |stack: &ItemStack| {
        if let Some(index) = COUNTED.iter().position(|item| *item == stack.item) {
            counts[index] += u32::from(stack.item_count);
        }
    };
    for player in players {
        let menu = player
            .player_screen_handler
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let behaviour = menu.get_behaviour();
        // The first slot is only the result of what lies in the others.
        for slot in &behaviour.slots[1..] {
            count(&slot.get_cloned_stack());
        }
        count(
            &behaviour
                .cursor_stack
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
    for entity in world.entities.load().iter() {
        if let Some(item) = entity.get_item_entity()
            && entity.get_entity().is_alive()
        {
            count(
                &item
                    .get_item_stack()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner),
            );
        }
    }
    counts
}

/// What a player can do with items and a sword, without anything that a server kicks for.
fn fight_packet(input: &mut Input) -> RawPacket {
    let mut payload = Vec::new();
    let id = match input.random.random_range(0..8) {
        0..4 => {
            // Mostly the armor, which the hits of the others wear off.
            let slot = if input.chance(60) {
                input.random.random_range(5..9_i16)
            } else {
                input.random.random_range(0..46)
            };
            // No container, no revision.
            payload.extend_from_slice(&[0, 0]);
            payload.extend_from_slice(&slot.to_be_bytes());
            let (button, mode) = input.pick(&[
                (0, 0),
                (1, 0),
                (0, 1),
                (0, 2),
                (1, 2),
                (40, 2),
                (0, 4),
                (1, 4),
                (0, 6),
            ]);
            // Nothing changed, and nothing on the cursor.
            payload.extend_from_slice(&[button, mode, 0, 0]);
            SClickSlot::to_id(CURRENT_MC_VERSION)
        }
        4..6 => {
            let target = input.entities.clone();
            Input::var_int(&mut payload, input.pick(&target));
            SAttack::to_id(CURRENT_MC_VERSION)
        }
        6 => {
            // Drops the stack or one of it, or swaps the hands.
            payload.push(input.pick(&[3, 4, 6]));
            payload.extend_from_slice(&[0; 10]);
            SPlayerAction::to_id(CURRENT_MC_VERSION)
        }
        _ => {
            payload.extend_from_slice(&[0, input.random.random_range(0..9)]);
            SSetHeldItem::to_id(CURRENT_MC_VERSION)
        }
    };
    RawPacket {
        id,
        payload: payload.into(),
    }
}

/// The players of a region tick at the same time, and every hit writes into the armor of another.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn players_who_fight_while_they_click_double_nothing() -> TestResult {
    const PLAYERS: usize = 4;
    const TICKS_PER_FIGHT: usize = 100;

    watch_panics();
    let folder = tempfile::tempdir()?;
    let server = test_support::server(&folder).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let (duration, mut input) = random_input();
    furnish(&world, &mut input, 0);
    for x in -6..=6 {
        for z in -6..=6 {
            for y in 64..67 {
                let air = Block::AIR.default_state.id;
                world.set_block_state(&BlockPos::new(x, y, z), air, BlockFlags::empty());
            }
        }
    }
    let mut players = Vec::new();
    for _ in 0..PLAYERS {
        let player = random_player(&server, &world, &mut input)?;
        player.set_gamemode(GameMode::Survival);
        players.push(player);
    }
    let start = Instant::now();
    let (mut ticks, mut hits, mut moved) = (0, 0, 0);
    let mut before = [0; COUNTED.len()];
    let mut armor_worn = false;
    while ticks < 2 * TICKS_PER_FIGHT || start.elapsed() < duration {
        if ticks % TICKS_PER_FIGHT == 0 {
            for entity in world.entities.load().iter() {
                entity.get_entity().remove();
            }
            for (index, player) in players.iter().enumerate() {
                let mut menu = player
                    .player_screen_handler
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                for slot in &menu.get_behaviour().slots {
                    slot.set_stack(ItemStack::EMPTY.clone());
                }
                *menu
                    .get_behaviour_mut()
                    .cursor_stack
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = ItemStack::EMPTY.clone();
                for (slot, item) in COUNTED.iter().enumerate() {
                    // Armor to its place, the rest to the hotbar.
                    let slot = if slot < 4 { 5 + slot } else { 32 + slot };
                    let count = if slot >= 38 { 16 } else { 1 };
                    menu.get_behaviour().slots[slot].set_stack(ItemStack::new(count, item));
                }
                drop(menu);
                let x = 0.5 + index as f64 * 0.5;
                player.get_entity().set_pos(Vector3::new(x, 64.0, 0.5));
            }
            tokio::task::block_in_place(|| server.tick());
            before = count_items(&world, &players);
        }
        let ids: Vec<_> = players.iter().map(|player| player.entity_id()).collect();
        let mut sent = Vec::new();
        for player in &players {
            player.set_health(20.0);
            assert!(
                !player.client.closed(),
                "a player was kicked after {sent:?}"
            );
            input.entities.clone_from(&ids);
            input.entities.retain(|id| *id != player.entity_id());
            for _ in 0..12 {
                let packet = fight_packet(&mut input);
                sent.push(describe(&packet));
                assert!(player.queue_inbound(packet));
            }
        }
        let health = |player: &Arc<Player>| player.living_entity.health.load();
        tokio::task::block_in_place(|| server.tick());
        ticks += 1;
        hits += players
            .iter()
            .filter(|player| health(player) < 20.0)
            .count();
        let after = count_items(&world, &players);
        moved += usize::from(after != before);
        for (index, item) in COUNTED.iter().enumerate() {
            assert!(
                after[index] <= before[index],
                "{} of {} became {} in tick {ticks} after {sent:#?}",
                before[index],
                item.registry_key,
                after[index]
            );
        }
        before = after;
        armor_worn |= players
            .iter()
            .any(|player| (36..40).any(|slot| player.inventory().get_stack(slot).get_damage() > 0));
    }
    report(&format!(
        "{ticks} ticks, {hits} hits, {moved} times fewer items"
    ));
    assert!(hits > 5, "only {hits} hits");
    assert!(armor_worn, "no hit reached the armor");
    server.stop();
    Ok(())
}
