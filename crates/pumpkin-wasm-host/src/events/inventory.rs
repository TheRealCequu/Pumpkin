use crate::state::PluginHostState;
use crate::{
    events::{ToFromWasmEvent, consume_player, from_wasm_block_position, to_wasm_block_position},
    pumpkin::plugin::event::{
        BrewEvent as BrewEventData, BrewingStandFuelEvent as BrewingStandFuelEventData,
        CraftItemEvent as CraftItemEventData, FurnaceBurnEvent as FurnaceBurnEventData,
        FurnaceExtractEvent as FurnaceExtractEventData, FurnaceSmeltEvent as FurnaceSmeltEventData,
        FurnaceStartSmeltEvent as FurnaceStartSmeltEventData,
        HopperInventorySearchEvent as HopperInventorySearchEventData,
        InventoryCreativeEvent as InventoryCreativeEventData,
        InventoryDragEvent as InventoryDragEventData,
        InventoryInteractEvent as InventoryInteractEventData,
        InventoryMoveItemEvent as InventoryMoveItemEventData,
        InventoryOpenEvent as InventoryOpenEventData,
        InventoryPickupItemEvent as InventoryPickupItemEventData,
        PrepareAnvilEvent as PrepareAnvilEventData,
        PrepareGrindstoneEvent as PrepareGrindstoneEventData,
        PrepareInventoryResultEvent as PrepareInventoryResultEventData,
        PrepareItemCraftEvent as PrepareItemCraftEventData,
        PrepareSmithingEvent as PrepareSmithingEventData, SmithItemEvent as SmithItemEventData,
        TradeSelectEvent as TradeSelectEventData,
    },
};
use pumpkin_core::plugin::inventory::{
    brew::BrewEvent, brewing_stand_fuel::BrewingStandFuelEvent, craft_item::CraftItemEvent,
    furnace_burn::FurnaceBurnEvent, furnace_extract::FurnaceExtractEvent,
    furnace_smelt::FurnaceSmeltEvent, furnace_start_smelt::FurnaceStartSmeltEvent,
    hopper_inventory_search::HopperInventorySearchEvent,
    inventory_creative::InventoryCreativeEvent, inventory_drag::InventoryDragEvent,
    inventory_interact::InventoryInteractEvent, inventory_move_item::InventoryMoveItemEvent,
    inventory_open::InventoryOpenEvent, inventory_pickup_item::InventoryPickupItemEvent,
    prepare_anvil::PrepareAnvilEvent, prepare_grindstone::PrepareGrindstoneEvent,
    prepare_inventory_result::PrepareInventoryResultEvent,
    prepare_item_craft::PrepareItemCraftEvent, prepare_smithing::PrepareSmithingEvent,
    smith_item::SmithItemEvent, trade_select::TradeSelectEvent,
};
use pumpkin_data::item_stack::ItemStack;
use pumpkin_util::text::TextComponent;

impl ToFromWasmEvent for InventoryOpenEvent {
    type Wit = InventoryOpenEventData;

    fn to_wasm_event(&self, state: &mut PluginHostState) -> Self::Wit {
        let target_world = state
            .add(self.world.clone())
            .expect("failed to add world resource");
        let player = state
            .add(self.player.clone())
            .expect("failed to add player resource");

        Self::Wit {
            target_world,
            player,
            block_pos: self.block_pos.map(to_wasm_block_position),
            window_type: self.window_type.map(crate::gui::to_wit_screen),
            cancelled: self.cancelled,
        }
    }

    fn from_wasm_event(data: Self::Wit, state: &mut PluginHostState) -> Self {
        Self {
            world: crate::events::consume_world(state, &data.target_world),
            player: consume_player(state, &data.player),
            block_pos: data.block_pos.map(from_wasm_block_position),
            window_type: data.window_type.map(crate::gui::from_wit_screen),
            sync_id: 0,
            title: TextComponent::text(""),
            cancelled: data.cancelled,
        }
    }

    fn apply_wasm_event(&mut self, data: Self::Wit, state: &mut PluginHostState) {
        self.cancelled = Self::from_wasm_event(data, state).cancelled;
    }
}

impl ToFromWasmEvent for InventoryDragEvent {
    type Wit = InventoryDragEventData;

    fn to_wasm_event(&self, state: &mut PluginHostState) -> Self::Wit {
        let player = state
            .add(self.player.clone())
            .expect("failed to add player resource");

        Self::Wit {
            player,
            cancelled: self.cancelled,
        }
    }

    fn from_wasm_event(data: Self::Wit, state: &mut PluginHostState) -> Self {
        Self {
            player: consume_player(state, &data.player),
            single_items: false,
            old_cursor: ItemStack::EMPTY.clone(),
            cursor: ItemStack::EMPTY.clone(),
            slots: Vec::new(),
            cancelled: data.cancelled,
        }
    }

    fn apply_wasm_event(&mut self, data: Self::Wit, state: &mut PluginHostState) {
        self.cancelled = Self::from_wasm_event(data, state).cancelled;
    }
}

impl ToFromWasmEvent for CraftItemEvent {
    type Wit = CraftItemEventData;

    fn to_wasm_event(&self, state: &mut PluginHostState) -> Self::Wit {
        let player = state
            .add(self.player.clone())
            .expect("failed to add player resource");

        Self::Wit {
            player,
            recipe_id: self.recipe_id.clone(),
            cancelled: self.cancelled,
        }
    }

    fn from_wasm_event(data: Self::Wit, state: &mut PluginHostState) -> Self {
        Self {
            player: consume_player(state, &data.player),
            recipe_id: data.recipe_id,
            cancelled: data.cancelled,
        }
    }
}

impl ToFromWasmEvent for FurnaceSmeltEvent {
    type Wit = FurnaceSmeltEventData;

    fn to_wasm_event(&self, _state: &mut PluginHostState) -> Self::Wit {
        Self::Wit {
            block_pos: to_wasm_block_position(self.block_pos),
            source_item: self.source_item.clone(),
            result_item: self.result_item.clone(),
            cancelled: self.cancelled,
        }
    }

    fn apply_wasm_event(&mut self, data: Self::Wit, _state: &mut PluginHostState) {
        self.cancelled = data.cancelled;
    }

    fn from_wasm_event(_data: Self::Wit, _state: &mut PluginHostState) -> Self {
        panic!("Cannot construct FurnaceSmeltEvent from WASM");
    }
}

impl ToFromWasmEvent for BrewEvent {
    type Wit = BrewEventData;

    fn to_wasm_event(&self, _state: &mut PluginHostState) -> Self::Wit {
        Self::Wit {
            block_pos: to_wasm_block_position(self.block_pos),
            fuel_level: self.fuel_level,
            cancelled: self.cancelled,
        }
    }

    fn apply_wasm_event(&mut self, data: Self::Wit, _state: &mut PluginHostState) {
        self.cancelled = data.cancelled;
    }

    fn from_wasm_event(_data: Self::Wit, _state: &mut PluginHostState) -> Self {
        panic!("Cannot construct BrewEvent from WASM");
    }
}

impl ToFromWasmEvent for BrewingStandFuelEvent {
    type Wit = BrewingStandFuelEventData;

    fn to_wasm_event(&self, _state: &mut PluginHostState) -> Self::Wit {
        Self::Wit {
            block_pos: to_wasm_block_position(self.block_pos),
            fuel_power: self.fuel_power,
            cancelled: self.cancelled,
        }
    }

    fn apply_wasm_event(&mut self, data: Self::Wit, _state: &mut PluginHostState) {
        self.fuel_power = data.fuel_power;
        self.cancelled = data.cancelled;
    }

    fn from_wasm_event(_data: Self::Wit, _state: &mut PluginHostState) -> Self {
        panic!("Cannot construct BrewingStandFuelEvent from WASM");
    }
}

impl ToFromWasmEvent for FurnaceBurnEvent {
    type Wit = FurnaceBurnEventData;

    fn to_wasm_event(&self, _state: &mut PluginHostState) -> Self::Wit {
        Self::Wit {
            block_pos: to_wasm_block_position(self.block_pos),
            fuel_item: self.fuel_item.clone(),
            burn_time: self.burn_time,
            cancelled: self.cancelled,
        }
    }

    fn apply_wasm_event(&mut self, data: Self::Wit, _state: &mut PluginHostState) {
        self.burn_time = data.burn_time;
        self.cancelled = data.cancelled;
    }

    fn from_wasm_event(_data: Self::Wit, _state: &mut PluginHostState) -> Self {
        panic!("Cannot construct FurnaceBurnEvent from WASM");
    }
}

impl ToFromWasmEvent for FurnaceExtractEvent {
    type Wit = FurnaceExtractEventData;

    fn to_wasm_event(&self, state: &mut PluginHostState) -> Self::Wit {
        let player = state
            .add(self.player.clone())
            .expect("failed to add player resource");

        Self::Wit {
            player,
            block_pos: to_wasm_block_position(self.block_pos),
            item_id: self.item_id.clone(),
            item_amount: self.item_amount,
            exp_gained: self.exp_gained,
        }
    }

    fn from_wasm_event(data: Self::Wit, state: &mut PluginHostState) -> Self {
        Self {
            player: consume_player(state, &data.player),
            block_pos: from_wasm_block_position(data.block_pos),
            item_id: data.item_id,
            item: ItemStack::EMPTY.clone(),
            item_amount: data.item_amount,
            exp_gained: data.exp_gained,
        }
    }

    fn apply_wasm_event(&mut self, data: Self::Wit, state: &mut PluginHostState) {
        self.exp_gained = Self::from_wasm_event(data, state).exp_gained;
    }
}

impl ToFromWasmEvent for FurnaceStartSmeltEvent {
    type Wit = FurnaceStartSmeltEventData;

    fn to_wasm_event(&self, _state: &mut PluginHostState) -> Self::Wit {
        Self::Wit {
            block_pos: to_wasm_block_position(self.block_pos),
            source_item: self.source_item.clone(),
            cooking_time: self.cooking_time,
            cancelled: self.cancelled,
        }
    }

    fn apply_wasm_event(&mut self, data: Self::Wit, _state: &mut PluginHostState) {
        self.cooking_time = data.cooking_time;
        self.cancelled = data.cancelled;
    }

    fn from_wasm_event(_data: Self::Wit, _state: &mut PluginHostState) -> Self {
        panic!("Cannot construct FurnaceStartSmeltEvent from WASM");
    }
}

impl ToFromWasmEvent for HopperInventorySearchEvent {
    type Wit = HopperInventorySearchEventData;

    fn to_wasm_event(&self, _state: &mut PluginHostState) -> Self::Wit {
        Self::Wit {
            block_pos: to_wasm_block_position(self.block_pos),
            search_pos: to_wasm_block_position(self.search_pos),
            cancelled: self.cancelled,
        }
    }

    fn from_wasm_event(data: Self::Wit, _state: &mut PluginHostState) -> Self {
        Self {
            block_pos: from_wasm_block_position(data.block_pos),
            search_pos: from_wasm_block_position(data.search_pos),
            cancelled: data.cancelled,
        }
    }
}

impl ToFromWasmEvent for InventoryCreativeEvent {
    type Wit = InventoryCreativeEventData;

    fn to_wasm_event(&self, state: &mut PluginHostState) -> Self::Wit {
        let player = state
            .add(self.player.clone())
            .expect("failed to add player resource");

        Self::Wit {
            player,
            slot: self.slot,
            item_id: self.item_id.clone(),
            item_count: self.item_count,
            cancelled: self.cancelled,
        }
    }

    fn from_wasm_event(data: Self::Wit, state: &mut PluginHostState) -> Self {
        Self {
            player: consume_player(state, &data.player),
            slot: data.slot,
            item_id: data.item_id,
            item_count: data.item_count,
            item: ItemStack::EMPTY.clone(),
            cancelled: data.cancelled,
        }
    }

    fn apply_wasm_event(&mut self, data: Self::Wit, state: &mut PluginHostState) {
        self.cancelled = Self::from_wasm_event(data, state).cancelled;
    }
}

impl ToFromWasmEvent for InventoryInteractEvent {
    type Wit = InventoryInteractEventData;

    fn to_wasm_event(&self, state: &mut PluginHostState) -> Self::Wit {
        let player = state
            .add(self.player.clone())
            .expect("failed to add player resource");

        Self::Wit {
            player,
            cancelled: self.cancelled,
        }
    }

    fn from_wasm_event(data: Self::Wit, state: &mut PluginHostState) -> Self {
        Self {
            player: consume_player(state, &data.player),
            cancelled: data.cancelled,
        }
    }
}

impl ToFromWasmEvent for InventoryMoveItemEvent {
    type Wit = InventoryMoveItemEventData;

    fn to_wasm_event(&self, state: &mut PluginHostState) -> Self::Wit {
        let target_world = state
            .add(self.world.clone())
            .expect("failed to add world resource");
        Self::Wit {
            target_world,
            source_pos: to_wasm_block_position(self.source_pos),
            target_pos: to_wasm_block_position(self.target_pos),
            item_id: self.item.item.registry_key.to_owned(),
            item_amount: self.item.item_count.into(),
            cancelled: self.cancelled,
        }
    }

    fn from_wasm_event(_data: Self::Wit, _state: &mut PluginHostState) -> Self {
        panic!("Cannot construct InventoryMoveItemEvent from WASM");
    }

    fn apply_wasm_event(&mut self, data: Self::Wit, state: &mut PluginHostState) {
        crate::events::consume_world(state, &data.target_world);
        self.cancelled = data.cancelled;
    }
}

impl ToFromWasmEvent for InventoryPickupItemEvent {
    type Wit = InventoryPickupItemEventData;

    fn to_wasm_event(&self, _state: &mut PluginHostState) -> Self::Wit {
        Self::Wit {
            block_pos: to_wasm_block_position(self.block_pos),
            item_entity_id: self.item.get_entity().entity_id,
            item_id: self
                .item
                .get_item_entity()
                .map_or_else(String::new, |item| {
                    let stack = item
                        .get_item_stack()
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    stack.item.registry_key.to_owned()
                }),
            cancelled: self.cancelled,
        }
    }

    fn from_wasm_event(_data: Self::Wit, _state: &mut PluginHostState) -> Self {
        panic!("Cannot construct InventoryPickupItemEvent from WASM");
    }

    fn apply_wasm_event(&mut self, data: Self::Wit, _state: &mut PluginHostState) {
        self.cancelled = data.cancelled;
    }
}

impl ToFromWasmEvent for PrepareAnvilEvent {
    type Wit = PrepareAnvilEventData;

    fn to_wasm_event(&self, state: &mut PluginHostState) -> Self::Wit {
        let player = state
            .add(self.player.clone())
            .expect("failed to add player resource");

        Self::Wit {
            player,
            rename_text: self.rename_text.clone(),
            repair_cost: self.repair_cost,
        }
    }

    fn from_wasm_event(data: Self::Wit, state: &mut PluginHostState) -> Self {
        Self {
            player: consume_player(state, &data.player),
            rename_text: data.rename_text,
            repair_cost: data.repair_cost,
        }
    }
}

impl ToFromWasmEvent for PrepareGrindstoneEvent {
    type Wit = PrepareGrindstoneEventData;

    fn to_wasm_event(&self, state: &mut PluginHostState) -> Self::Wit {
        let player = state
            .add(self.player.clone())
            .expect("failed to add player resource");

        Self::Wit {
            player,
            result_item: self.result_item.clone(),
        }
    }

    fn from_wasm_event(data: Self::Wit, state: &mut PluginHostState) -> Self {
        Self {
            player: consume_player(state, &data.player),
            result_item: data.result_item,
        }
    }
}

impl ToFromWasmEvent for PrepareInventoryResultEvent {
    type Wit = PrepareInventoryResultEventData;

    fn to_wasm_event(&self, state: &mut PluginHostState) -> Self::Wit {
        let player = state
            .add(self.player.clone())
            .expect("failed to add player resource");

        Self::Wit {
            player,
            result_item: self.result_item.clone(),
        }
    }

    fn from_wasm_event(data: Self::Wit, state: &mut PluginHostState) -> Self {
        Self {
            player: consume_player(state, &data.player),
            result_item: data.result_item,
        }
    }
}

impl ToFromWasmEvent for PrepareItemCraftEvent {
    type Wit = PrepareItemCraftEventData;

    fn to_wasm_event(&self, state: &mut PluginHostState) -> Self::Wit {
        let player = state
            .add(self.player.clone())
            .expect("failed to add player resource");

        Self::Wit {
            player,
            recipe_id: self.recipe_id.clone(),
            cancelled: self.cancelled,
        }
    }

    fn from_wasm_event(data: Self::Wit, state: &mut PluginHostState) -> Self {
        Self {
            player: consume_player(state, &data.player),
            recipe_id: data.recipe_id,
            cancelled: data.cancelled,
        }
    }
}

impl ToFromWasmEvent for PrepareSmithingEvent {
    type Wit = PrepareSmithingEventData;

    fn to_wasm_event(&self, state: &mut PluginHostState) -> Self::Wit {
        let player = state
            .add(self.player.clone())
            .expect("failed to add player resource");

        Self::Wit {
            player,
            result_item: self.result_item.clone(),
        }
    }

    fn from_wasm_event(data: Self::Wit, state: &mut PluginHostState) -> Self {
        Self {
            player: consume_player(state, &data.player),
            result_item: data.result_item,
        }
    }
}

impl ToFromWasmEvent for SmithItemEvent {
    type Wit = SmithItemEventData;

    fn to_wasm_event(&self, state: &mut PluginHostState) -> Self::Wit {
        let player = state
            .add(self.player.clone())
            .expect("failed to add player resource");

        Self::Wit {
            player,
            recipe_id: self.recipe_id.clone(),
            cancelled: self.cancelled,
        }
    }

    fn from_wasm_event(data: Self::Wit, state: &mut PluginHostState) -> Self {
        Self {
            player: consume_player(state, &data.player),
            recipe_id: data.recipe_id,
            cancelled: data.cancelled,
        }
    }
}

impl ToFromWasmEvent for TradeSelectEvent {
    type Wit = TradeSelectEventData;

    fn to_wasm_event(&self, state: &mut PluginHostState) -> Self::Wit {
        let player = state
            .add(self.player.clone())
            .expect("failed to add player resource");

        Self::Wit {
            player,
            slot_index: self.slot_index,
            cancelled: self.cancelled,
        }
    }

    fn from_wasm_event(data: Self::Wit, state: &mut PluginHostState) -> Self {
        Self {
            player: consume_player(state, &data.player),
            slot_index: data.slot_index,
            cancelled: data.cancelled,
        }
    }
}
