//! What one bot knows about the world, its inventory and the other players.

use std::collections::HashMap;

use pumpkin_data::{
    Block, BlockStateId,
    data_component::DataComponent,
    data_component_impl::{CustomDataImpl, CustomNameImpl},
    entity::EntityType,
    item_stack::ItemStack,
    packet::CURRENT_MC_VERSION,
};
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use pumpkin_protocol::{
    RawPacket, ServerPacket,
    codec::item_stack_seralizer::ItemStackSerializer,
    java::client::{
        config::CRegistryData,
        play::{
            CAcknowledgeBlockChange, CActionBar, CAddResourcePack, CBlockUpdate, CChunkData,
            CCloseContainer, CCommands, CCustomPayload, CDisguisedChatMessage, CEntityPositionSync,
            CGameEvent, CLogin, CMultiBlockUpdate, COpenMountScreen, COpenScreen, CPlayShowDialog,
            CPlayerAbilities, CPlayerChatMessage, CPlayerInfoUpdate, CRecipeBookAdd,
            CRemoveEntities, CRemovePlayerInfo, CRespawn, CSetContainerContent, CSetContainerSlot,
            CSetCursorItem, CSetExperience, CSetHealth, CSetPlayerInventory, CSetSelectedSlot,
            CSpawnEntity, CSubtitle, CSystemChatMessage, CTabList, CTeleportEntity, CTitleText,
            CUnloadChunk, CUpdateEntityPos, CUpdateEntityPosRot, CUpdateObjectives,
            PlayerInfoFlags,
        },
    },
    packet::MultiVersionJavaPacket,
    ser::{NetworkReadExt, NetworkReadSliceExt, ReadingError, nbt_tag_to_json},
};
use pumpkin_util::{
    text::TextComponent,
    translation::{Locale, get_translation},
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{chunk::Chunk, commands};

/// Slots of `InventoryMenu`.
const INVENTORY_SLOTS: usize = 46;
const HOTBAR_SLOT: usize = 36;
/// Not one of Minecraft's menu types.
const MOUNT_WINDOW: i32 = -1;
/// The main inventory and the hotbar, the last slots of every window that shows them.
const CARRIED_SLOTS: usize = 36;
const FIRST_CARRIED_SLOT: usize = 9;
const GAME_EVENT_CHANGE_GAME_MODE: u8 = 3;
const ABILITY_FLYING: i8 = 2;
/// Vanilla `ClientboundMoveEntityPacket` counts in this part of a block.
const MOVE_STEP: f64 = 4096.0;

/// How much of a packet is shown that can't be read.
const SHOWN_BYTES: usize = 400;

pub struct Entity {
    pub uuid: Uuid,
    pub kind: &'static str,
    pub position: [f64; 3],
}

struct TabEntry {
    name: String,
    listed: bool,
    display_name: Option<String>,
}

pub struct Window {
    pub id: i32,
    kind: i32,
    title: String,
    slots: Vec<Value>,
}

/// How a chat type puts the name and the text together.
struct ChatType {
    pattern: String,
    parameters: Vec<String>,
}

pub struct View {
    pub entity_id: i32,
    pub health: f32,
    pub flying: bool,
    pub window: Option<Window>,
    pub revision: i32,
    pub held: u8,
    /// The last sequence number the server has confirmed.
    pub acknowledged: i32,
    pub entities: HashMap<i32, Entity>,
    food: i32,
    level: i32,
    game_mode: u8,
    dimension: String,
    min_y: i32,
    chunks: HashMap<[i32; 2], Chunk>,
    inventory: Vec<Value>,
    cursor: Value,
    players: HashMap<Uuid, TabEntry>,
    chat_types: Vec<ChatType>,
    /// Name and lowest block of the dimension types.
    dimension_types: Vec<i32>,
    commands: Vec<String>,
    /// The packets that this bot could not read.
    unreadable: Vec<String>,
    /// The first one that the recipe book got last, by the number of the server.
    recipe: Option<i32>,
}

type Events<'a> = &'a mut dyn FnMut(Value);

impl View {
    pub fn new() -> Self {
        Self {
            entity_id: 0,
            health: 20.0,
            flying: false,
            window: None,
            revision: 0,
            held: 0,
            acknowledged: 0,
            entities: HashMap::new(),
            food: 20,
            level: 0,
            game_mode: 0,
            dimension: String::new(),
            min_y: 0,
            chunks: HashMap::new(),
            inventory: vec![Value::Null; INVENTORY_SLOTS],
            cursor: Value::Null,
            players: HashMap::new(),
            chat_types: Vec::new(),
            dimension_types: Vec::new(),
            commands: Vec::new(),
            recipe: None,
            unreadable: Vec::new(),
        }
    }

    pub fn state(&self) -> Value {
        json!({
            "entity": self.entity_id,
            "health": self.health,
            "food": self.food,
            "level": self.level,
            "game_mode": self.game_mode,
            "dimension": self.dimension,
            "flying": self.flying,
            "held": self.held,
            "cursor": self.cursor,
            "inventory": self.inventory,
            "window": self.window.as_ref().map(|window| json!({
                "id": window.id,
                "type": window.kind,
                "title": window.title,
                "slots": window.slots,
            })),
            "commands": self.commands,
            "recipe": self.recipe,
            "unreadable": self.unreadable,
        })
    }

    pub fn players(&self) -> Value {
        let players = self.players.values().map(|player| {
            json!({
                "name": player.name,
                "listed": player.listed,
                "display_name": player.display_name,
            })
        });
        Value::Array(players.collect())
    }

    pub fn entities(&self) -> Value {
        let entities = self.entities.iter().map(|(id, entity)| {
            json!({
                "id": id,
                "type": entity.kind,
                "name": self.players.get(&entity.uuid).map(|player| &player.name),
                "position": entity.position,
            })
        });
        Value::Array(entities.collect())
    }

    /// The state the client shows at a position, `None` where it has no chunk.
    pub fn block_state(&self, position: [i32; 3]) -> Option<BlockStateId> {
        let [x, _, z] = position;
        let state = self.chunks.get(&[x >> 4, z >> 4])?;
        state
            .get(self.min_y, position)
            .ok()?
            .and_then(BlockStateId::new)
    }

    /// What is on the cursor belongs to the window.
    pub fn close_window(&mut self) -> Option<Window> {
        self.cursor = Value::Null;
        self.window.take()
    }

    /// The next click says that the cursor will be empty. The server only sends what differs.
    pub fn expect_empty_cursor(&mut self) {
        self.cursor = Value::Null;
    }

    /// A client takes what it drops out of the hand itself.
    pub fn expect_drop(&mut self, all: bool) {
        let Some(held) = self.inventory.get_mut(HOTBAR_SLOT + usize::from(self.held)) else {
            return;
        };
        let count = held["count"].as_i64().unwrap_or(0);
        if all || count <= 1 {
            *held = Value::Null;
        } else {
            held["count"] = (count - 1).into();
        }
    }

    /// Takes in one packet of the play state. A packet that can't be read is written down, the
    /// connection goes on.
    pub fn apply(&mut self, packet: &RawPacket, events: Events<'_>) {
        if let Err(err) = self.try_apply(packet, events) {
            let start = &packet.payload[..packet.payload.len().min(SHOWN_BYTES)];
            let text = format!("packet {}: {err}: {}", packet.id, start.escape_ascii());
            if !self.unreadable.contains(&text) {
                self.unreadable.push(text);
            }
        }
    }

    pub fn read_registry(&mut self, packet: &RawPacket) -> Result<(), ReadingError> {
        let version = &CURRENT_MC_VERSION;
        if packet.id != CRegistryData::to_id(*version) {
            return Ok(());
        }
        let mut read = &packet.payload[..];
        let registry = read.get_str_borrowed()?;
        if !matches!(registry, "minecraft:chat_type" | "minecraft:dimension_type") {
            return Ok(());
        }
        for _ in 0..read.get_var_int()?.0 {
            let _name = read.get_str_borrowed()?;
            let data = if read.get_bool()? {
                read.get_compound_nbt(version)?.unwrap_or_default()
            } else {
                NbtCompound::new()
            };
            if registry == "minecraft:chat_type" {
                self.chat_types.push(ChatType::from_nbt(&data));
            } else {
                self.dimension_types
                    .push(data.get_int("min_y").unwrap_or(0));
            }
        }
        Ok(())
    }

    fn enter_world(&mut self, dimension_type: i32, dimension: String) {
        self.min_y = usize::try_from(dimension_type)
            .ok()
            .and_then(|id| self.dimension_types.get(id))
            .copied()
            .unwrap_or(0);
        if self.dimension != dimension {
            self.chunks.clear();
        }
        self.dimension = dimension;
        self.entities.clear();
        self.close_window();
    }

    #[expect(clippy::too_many_lines, reason = "one arm for each packet")]
    fn try_apply(&mut self, packet: &RawPacket, events: Events<'_>) -> Result<(), ReadingError> {
        let version = &CURRENT_MC_VERSION;
        let mut read = &packet.payload[..];
        let read = &mut read;
        match packet.id {
            id if id == CLogin::to_id(*version) => {
                self.entity_id = read.get_i32_be()?;
                let _hardcore = read.get_bool()?;
                for _ in 0..read.get_var_int()?.0 {
                    read.get_str_borrowed()?;
                }
                for _ in 0..3 {
                    read.get_var_int()?; // Players, view distance, simulation distance
                }
                for _ in 0..3 {
                    read.get_bool()?; // Debug info, respawn screen, limited crafting
                }
                self.read_spawn(read)?;
            }
            id if id == CRespawn::to_id(*version) => {
                self.read_spawn(read)?;
                events(json!({"event": "respawn", "dimension": self.dimension}));
            }
            id if id == CCommands::to_id(*version) => {
                self.commands = commands::read_names(read)?;
            }
            id if id == CSystemChatMessage::to_id(*version) => {
                let text = read_text(read)?;
                let kind = if read.get_bool()? {
                    "action_bar"
                } else {
                    "chat"
                };
                events(json!({"event": kind, "text": text, "from": null}));
            }
            id if id == CPlayerChatMessage::to_id(*version) => {
                let (sender, text) = self.read_player_chat(read)?;
                let from = self.players.get(&sender).map(|player| &player.name);
                events(json!({"event": "chat", "text": text, "from": from}));
            }
            id if id == CDisguisedChatMessage::to_id(*version) => {
                let content = read_text(read)?;
                let text = self.read_chat_type(read, &content)?;
                events(json!({"event": "chat", "text": text, "from": null}));
            }
            id if id == CPlayShowDialog::to_id(*version) => events(json!({"event": "dialog"})),
            id if id == CActionBar::to_id(*version) => {
                let text = read_text(read)?;
                events(json!({"event": "action_bar", "text": text}));
            }
            id if id == CTitleText::to_id(*version) => {
                let text = read_text(read)?;
                events(json!({"event": "title", "text": text}));
            }
            id if id == CSubtitle::to_id(*version) => {
                let text = read_text(read)?;
                events(json!({"event": "subtitle", "text": text}));
            }
            id if id == CTabList::to_id(*version) => {
                let header = read_text(read)?;
                let footer = read_text(read)?;
                events(json!({"event": "tab_list", "header": header, "footer": footer}));
            }
            id if id == CChunkData::to_id(*version) => {
                let (position, chunk) = Chunk::read(&packet.payload)?;
                self.chunks.insert(position, chunk);
            }
            id if id == CUnloadChunk::to_id(*version) => {
                let position = CUnloadChunk::read(read, version)?;
                self.chunks.remove(&[position.x, position.z]);
            }
            id if id == CBlockUpdate::to_id(*version) => {
                let position = read.get_block_pos(version)?.0;
                let state = read.get_var_int()?.0 as u16;
                self.set_block([position.x, position.y, position.z], state);
            }
            id if id == CMultiBlockUpdate::to_id(*version) => {
                for (position, state) in CMultiBlockUpdate::read(read, version)?.updates.iter() {
                    let position = position.0;
                    self.set_block([position.x, position.y, position.z], state.as_u16());
                }
            }
            id if id == CAcknowledgeBlockChange::to_id(*version) => {
                self.acknowledged = read.get_var_int()?.0;
            }
            id if id == CSpawnEntity::to_id(*version) => {
                let entity = CSpawnEntity::read_packet_data(read, version)?;
                let kind = EntityType::from_raw(entity.r#type.0 as u16);
                self.entities.insert(
                    entity.entity_id.0,
                    Entity {
                        uuid: entity.entity_uuid,
                        kind: kind.map_or("unknown", |kind| kind.resource_name),
                        position: [entity.position.x, entity.position.y, entity.position.z],
                    },
                );
            }
            id if id == CRemoveEntities::to_id(*version) => {
                for _ in 0..read.get_var_int()?.0 {
                    self.entities.remove(&read.get_var_int()?.0);
                }
            }
            id if id == CUpdateEntityPos::to_id(*version)
                || id == CUpdateEntityPosRot::to_id(*version) =>
            {
                self.move_entity(read)?;
            }
            id if id == CEntityPositionSync::to_id(*version) => {
                let entity = read.get_var_int()?.0;
                if read.get_var_int()?.0 == 0 {
                    self.place_entity(entity, read)?;
                } else {
                    // `PositionPath.Stepped`: each step has the ticks that it takes.
                    for _ in 0..read.get_var_int()?.0 {
                        self.place_entity(entity, read)?;
                        read.get_var_int()?;
                    }
                }
            }
            id if id == CTeleportEntity::to_id(*version) => {
                let entity = read.get_var_int()?.0;
                self.place_entity(entity, read)?;
            }
            id if id == CPlayerInfoUpdate::to_id(*version) => self.read_player_info(read)?,
            id if id == CRemovePlayerInfo::to_id(*version) => {
                for _ in 0..read.get_var_int()?.0 {
                    self.players.remove(&read.get_uuid()?);
                }
            }
            id if id == CSetHealth::to_id(*version) => {
                let health = CSetHealth::read(read, version)?;
                self.food = health.food.0;
                if health.health <= 0.0 && self.health > 0.0 {
                    events(json!({"event": "death"}));
                }
                self.health = health.health;
            }
            id if id == CCustomPayload::to_id(*version) => {
                let channel = read.get_str_bounded(256)?;
                let text = String::from_utf8_lossy(read).into_owned();
                events(json!({"event": "payload", "channel": channel, "text": text}));
            }
            id if id == CAddResourcePack::to_id(*version) => {
                events(json!({"event": "pack", "pack": read.get_uuid()?.to_string()}));
            }
            id if id == CUpdateObjectives::to_id(*version) => {
                events(json!({"event": "objective", "name": read.get_str_bounded(256)?}));
            }
            id if id == CSetExperience::to_id(*version) => {
                self.level = CSetExperience::read(read, version)?.level.0;
            }
            id if id == CGameEvent::to_id(*version) => {
                let event = read.get_u8()?;
                let value = read.get_f32_be()?;
                if event == GAME_EVENT_CHANGE_GAME_MODE {
                    self.game_mode = value as u8;
                    events(json!({"event": "game_mode", "game_mode": self.game_mode}));
                }
            }
            id if id == CPlayerAbilities::to_id(*version) => {
                self.flying = read.get_i8()? & ABILITY_FLYING != 0;
            }
            id if id == CSetSelectedSlot::to_id(*version) => {
                self.held = read.get_var_int()?.0 as u8;
            }
            id if id == CRecipeBookAdd::to_id(*version) => {
                if read.get_var_int()?.0 > 0 {
                    self.recipe = Some(read.get_var_int()?.0);
                }
            }
            id if id == COpenMountScreen::to_id(*version) => {
                let id = read.get_var_int()?.0;
                events(json!({"event": "window_opened", "id": id}));
                self.window = Some(Window {
                    id,
                    kind: MOUNT_WINDOW,
                    title: String::new(),
                    slots: Vec::new(),
                });
            }
            id if id == COpenScreen::to_id(*version) => {
                let id = read.get_var_int()?.0;
                let kind = read.get_var_int()?.0;
                let title = read_text(read)?;
                events(json!({"event": "window_opened", "id": id, "type": kind, "title": title}));
                self.window = Some(Window {
                    id,
                    kind,
                    title,
                    slots: Vec::new(),
                });
            }
            id if id == CCloseContainer::to_id(*version) => {
                self.close_window();
                events(json!({"event": "window_closed"}));
            }
            id if id == CSetContainerContent::to_id(*version) => self.read_contents(read)?,
            id if id == CSetContainerSlot::to_id(*version) => {
                let id = read.get_container_id(version)?.0;
                self.revision = read.get_var_int()?.0;
                let slot = read.get_i16_be()? as usize;
                self.set_slot(id, slot, read_item(read)?);
            }
            id if id == CSetCursorItem::to_id(*version) => self.cursor = read_item(read)?,
            id if id == CSetPlayerInventory::to_id(*version) => {
                let slot = read.get_var_int()?.0 as usize;
                let slot = match slot {
                    0..=8 => slot + 36,   // Hotbar
                    36..=39 => 44 - slot, // Boots to helmet
                    40 => 45,             // Offhand
                    _ => slot,
                };
                self.set_slot(0, slot, read_item(read)?);
            }
            _ => {}
        }
        Ok(())
    }

    /// Reads `CommonPlayerSpawnInfo` up to the game mode.
    fn read_spawn(&mut self, read: &mut &[u8]) -> Result<(), ReadingError> {
        let dimension_type = read.get_var_int()?.0;
        let dimension = read.get_str()?.into_string();
        self.enter_world(dimension_type, dimension);
        self.game_mode = read.get_var_int()?.0 as u8;
        Ok(())
    }

    fn read_player_chat(&self, read: &mut &[u8]) -> Result<(Uuid, String), ReadingError> {
        const SIGNATURE_BYTES: usize = 256;
        let _global_index = read.get_var_int()?;
        let sender = read.get_uuid()?;
        let _index = read.get_var_int()?;
        if read.get_bool()? {
            read.read_slice_borrowed(SIGNATURE_BYTES)?;
        }
        let signed = read.get_str()?.into_string();
        let _timestamp = read.get_i64_be()?;
        let _salt = read.get_i64_be()?;
        for _ in 0..read.get_var_int()?.0 {
            if read.get_var_int()?.0 == 0 {
                read.read_slice_borrowed(SIGNATURE_BYTES)?;
            }
        }
        let content = if read.get_bool()? {
            read_text(read)?
        } else {
            signed
        };
        // Partly filtered messages have a mask.
        if read.get_var_int()?.0 == 2 {
            for _ in 0..read.get_var_int()?.0 {
                read.get_i64_be()?;
            }
        }
        Ok((sender, self.read_chat_type(read, &content)?))
    }

    /// Reads a `ChatType.Bound` and decorates the content like the client does.
    fn read_chat_type(&self, read: &mut &[u8], content: &str) -> Result<String, ReadingError> {
        let id = read.get_var_int()?.0;
        let sender = read_text(read)?;
        let target = if read.get_bool()? {
            read_text(read)?
        } else {
            String::new()
        };
        let chat_type = usize::try_from(id - 1)
            .ok()
            .and_then(|id| self.chat_types.get(id))
            .ok_or_else(|| ReadingError::Message(format!("Unknown chat type {id}")))?;
        let mut text = chat_type.pattern.clone();
        for parameter in &chat_type.parameters {
            let value: &str = match parameter.as_str() {
                "sender" => &sender,
                "target" => &target,
                _ => content,
            };
            text = text.replacen("%s", value, 1);
        }
        Ok(text)
    }

    fn read_player_info(&mut self, read: &mut &[u8]) -> Result<(), ReadingError> {
        let flags = PlayerInfoFlags::from_bits_truncate(read.get_u8()?);
        for _ in 0..read.get_var_int()?.0 {
            let uuid = read.get_uuid()?;
            if flags.contains(PlayerInfoFlags::ADD_PLAYER) {
                let name = read.get_str()?.into_string();
                for _ in 0..read.get_var_int()?.0 {
                    read.get_str_borrowed()?;
                    read.get_str_borrowed()?;
                    if read.get_bool()? {
                        read.get_str_borrowed()?;
                    }
                }
                let player = TabEntry {
                    name,
                    listed: false,
                    display_name: None,
                };
                self.players.insert(uuid, player);
            }
            if flags.contains(PlayerInfoFlags::INITIALIZE_CHAT) && read.get_bool()? {
                read.get_uuid()?;
                read.get_i64_be()?;
                for _ in 0..2 {
                    let length = read.get_var_int()?.0 as usize;
                    read.read_slice_borrowed(length)?;
                }
            }
            if flags.contains(PlayerInfoFlags::UPDATE_GAME_MODE) {
                read.get_var_int()?;
            }
            let mut player = self.players.get_mut(&uuid);
            if flags.contains(PlayerInfoFlags::UPDATE_LISTED) {
                let listed = read.get_bool()?;
                if let Some(player) = &mut player {
                    player.listed = listed;
                }
            }
            if flags.contains(PlayerInfoFlags::UPDATE_LATENCY) {
                read.get_var_int()?;
            }
            if flags.contains(PlayerInfoFlags::UPDATE_DISPLAY_NAME) {
                let name = if read.get_bool()? {
                    Some(read_text(read)?)
                } else {
                    None
                };
                if let Some(player) = &mut player {
                    player.display_name = name;
                }
            }
            if flags.contains(PlayerInfoFlags::UPDATE_LIST_PRIORITY) {
                read.get_var_int()?;
            }
            if flags.contains(PlayerInfoFlags::UPDATE_HAT) {
                read.get_bool()?;
            }
        }
        Ok(())
    }

    fn read_contents(&mut self, read: &mut &[u8]) -> Result<(), ReadingError> {
        let id = read.get_container_id(&CURRENT_MC_VERSION)?.0;
        self.revision = read.get_var_int()?.0;
        let count = read.get_var_int()?.0 as usize;
        if let Some(window) = &mut self.window
            && window.id == id
        {
            window.slots = vec![Value::Null; count];
        }
        for slot in 0..count {
            self.set_slot(id, slot, read_item(read)?);
        }
        self.cursor = read_item(read)?;
        Ok(())
    }

    /// Writes a slot of a window. The player's own slots at its end are also those of window 0.
    fn set_slot(&mut self, id: i32, slot: usize, item: Value) {
        let own = if id == 0 {
            Some(slot)
        } else if let Some(window) = &mut self.window
            && window.id == id
            && let Some(entry) = window.slots.get_mut(slot)
        {
            entry.clone_from(&item);
            (slot + CARRIED_SLOTS)
                .checked_sub(window.slots.len())
                .filter(|_| window.slots.len() > CARRIED_SLOTS)
                .map(|slot| slot + FIRST_CARRIED_SLOT)
        } else {
            None
        };
        if let Some(entry) = own.and_then(|slot| self.inventory.get_mut(slot)) {
            *entry = item;
        }
    }

    fn set_block(&mut self, position: [i32; 3], state: u16) {
        let [x, _, z] = position;
        if let Some(chunk) = self.chunks.get_mut(&[x >> 4, z >> 4]) {
            chunk.set(position, state);
        }
    }

    /// `VecDelta.read`: one way, or several steps with the ticks that each takes.
    fn move_entity(&mut self, read: &mut &[u8]) -> Result<(), ReadingError> {
        let id = read.get_var_int()?.0;
        let steps = read.get_var_int()?.0 >> 1;
        if steps > 0 {
            read.get_bool()?;
        }
        for _ in 0..steps.max(1) {
            if steps > 0 {
                read.get_var_int()?;
            }
            let delta = [read.get_i16_be()?, read.get_i16_be()?, read.get_i16_be()?];
            if let Some(entity) = self.entities.get_mut(&id) {
                for (value, delta) in entity.position.iter_mut().zip(delta) {
                    *value += f64::from(delta) / MOVE_STEP;
                }
            }
        }
        Ok(())
    }

    fn place_entity(&mut self, id: i32, read: &mut &[u8]) -> Result<(), ReadingError> {
        let position = [read.get_f64_be()?, read.get_f64_be()?, read.get_f64_be()?];
        if let Some(entity) = self.entities.get_mut(&id) {
            entity.position = position;
        }
        Ok(())
    }
}

impl ChatType {
    fn from_nbt(data: &NbtCompound) -> Self {
        let chat = data.get_compound("chat");
        let key = chat
            .and_then(|chat| chat.get_string("translation_key"))
            .unwrap_or("%s");
        let pattern = if key.contains('%') {
            key.to_owned()
        } else {
            get_translation(&format!("minecraft:{key}"), Locale::EnUs)
        };
        let parameters = chat
            .and_then(|chat| chat.get_list("parameters"))
            .unwrap_or_default()
            .iter()
            .filter_map(NbtTag::extract_string)
            .map(ToString::to_string)
            .collect();
        Self {
            pattern,
            parameters,
        }
    }
}

/// A component as a player reads it. `TextComponent` only knows the ids of a `show_entity` as text,
/// so the hover events are left out when it can't read them.
pub fn read_text(read: &mut &[u8]) -> Result<String, ReadingError> {
    let version = &CURRENT_MC_VERSION;
    let mut again = *read;
    if let Ok(component) = read.get_component(version) {
        return Ok(component.get_text());
    }
    let nbt = again
        .get_nbt(version)?
        .ok_or_else(|| ReadingError::Message("a component without a value".into()))?;
    *read = again;
    let mut json = nbt_tag_to_json(&nbt);
    remove_hover_events(&mut json);
    serde_json::from_value::<TextComponent>(json)
        .map(TextComponent::get_text)
        .map_err(|err| ReadingError::Message(err.to_string()))
}

fn remove_hover_events(json: &mut Value) {
    match json {
        Value::Array(values) => values.iter_mut().for_each(remove_hover_events),
        Value::Object(values) => {
            values.remove("hover_event");
            values.values_mut().for_each(remove_hover_events);
        }
        _ => {}
    }
}

/// The block as in commands, `minecraft:chest[facing=north]`.
pub fn block_text(state: BlockStateId) -> String {
    let block = Block::from_state_id(state);
    let properties: Vec<_> = block
        .property_values(state)
        .map(|property| format!("{}={}", property.key_str(), property.value_str()))
        .collect();
    let name = block.name.trim_start_matches("minecraft:");
    if properties.is_empty() {
        format!("minecraft:{name}")
    } else {
        format!("minecraft:{name}[{}]", properties.join(","))
    }
}

fn read_item(read: &mut &[u8]) -> Result<Value, ReadingError> {
    let stack = ItemStackSerializer::read_with_version(read, &CURRENT_MC_VERSION)?;
    Ok(item_json(&stack.0))
}

fn item_json(stack: &ItemStack) -> Value {
    if stack.is_empty() {
        return Value::Null;
    }
    let mut item = json!({
        "id": format!("minecraft:{}", stack.item.registry_key),
        "count": stack.item_count,
    });
    if let Some(data) = stack.get_data_component::<CustomDataImpl>() {
        item["data"] = nbt_tag_to_json(&NbtTag::Compound(data.data.clone()));
    }
    if let Some(name) = stack.get_data_component::<CustomNameImpl>() {
        item["name"] = json!(TextComponent::get_text(name.name.clone()));
    }
    let components: Vec<_> = stack
        .patch
        .iter()
        .filter(|(_, value)| value.is_some())
        .map(|(component, _)| DataComponent::to_name(*component))
        .collect();
    if !components.is_empty() {
        item["components"] = json!(components);
    }
    item
}

#[cfg(test)]
mod tests {
    use super::read_text;

    /// `/tell` and the join message link the player's name to the player.
    #[test]
    fn the_id_of_an_entity_may_be_numbers() {
        let mut read = &b"\x0a\x08\x00\x04text\x00\x05Admin\x0a\x00\x0bhover_event\
            \x08\x00\x06action\x00\x0bshow_entity\x08\x00\x02id\x00\x10minecraft:player\
            \x0b\x00\x04uuid\x00\x00\x00\x040123456789abcdef\x00\x00rest"[..];
        let text = read_text(&mut read).map_err(|err| err.to_string());
        assert_eq!(text.as_deref(), Ok("Admin"));
        assert_eq!(read, b"rest");
    }
}
