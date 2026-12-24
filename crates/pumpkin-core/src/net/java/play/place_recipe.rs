#[allow(clippy::wildcard_imports)]
use super::*;
use crate::entity::player::held_calls::HeldCalls;
use crate::plugin::api::events::player::player_recipe_book_click::PlayerRecipeBookClickEvent;

impl JavaClient {
    #[allow(clippy::too_many_lines)]
    pub fn handle_place_recipe(
        &self,
        server: &Arc<Server>,
        player: &Arc<Player>,
        packet: &SPlaceRecipe,
    ) {
        use crate::net::java::recipe_helper::{
            GenericIngredient, compute_biggest_craftable, take_n_ingredient,
        };
        use crate::server::recipe::DynamicRecipe;
        use pumpkin_data::recipes::{
            CookingRecipeType, CraftingRecipeTypes, RECIPES_COOKING, RECIPES_CRAFTING,
        };
        use pumpkin_data::screen::WindowType;
        use pumpkin_inventory::crafting::{
            crafting_screen_handler::CraftingTableScreenHandler, recipe_provider::RecipeProvider,
        };
        use pumpkin_inventory::furnace_like::furnace_like_screen_handler::FurnaceLikeScreenHandler;
        use pumpkin_inventory::player::player_screen_handler::PlayerScreenHandler;

        let target_id = packet.recipe_display_id.0 as usize;
        let use_max = packet.use_max_items;

        // Count crafting display IDs.
        let crafting_display_count = RECIPES_CRAFTING
            .iter()
            .filter(|r| {
                !matches!(
                    r,
                    CraftingRecipeTypes::CraftingSpecial(_)
                        | CraftingRecipeTypes::CraftingDecoratedPot { .. }
                )
            })
            .count();
        let cooking_display_count = RECIPES_COOKING.len();
        let dynamic_recipes = server.recipe_manager.get_dynamic_recipes();

        let screen_handler_arc = player
            .current_screen_handler
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let (window_type, grid_width, crafting_inv) = {
            let handler = screen_handler_arc
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // Menus of plugins have the same window types, but other rules for their items.
            let menu = handler.as_any();
            let has_recipe_book = menu.is::<CraftingTableScreenHandler>()
                || menu.is::<PlayerScreenHandler>()
                || menu.is::<FurnaceLikeScreenHandler>();
            if !has_recipe_book
                || player.gamemode.load() == GameMode::Spectator
                || !handler.can_use(player.as_ref())
                || i32::from(packet.container_id) != i32::from(handler.sync_id())
            {
                return;
            }
            let win_type = handler.window_type();
            match win_type {
                Some(WindowType::Crafting) => (
                    win_type,
                    3usize,
                    handler.get_behaviour().slots[1].get_inventory(),
                ),
                None => (
                    win_type,
                    2usize,
                    handler.get_behaviour().slots[1].get_inventory(),
                ),
                Some(WindowType::Furnace | WindowType::BlastFurnace | WindowType::Smoker) => (
                    win_type,
                    1usize,
                    handler.get_behaviour().slots[0].get_inventory(),
                ),
                _ => return,
            }
        };

        let is_cooking_window = matches!(
            window_type,
            Some(WindowType::Furnace | WindowType::BlastFurnace | WindowType::Smoker)
        );
        let grid_size = if is_cooking_window {
            1
        } else {
            grid_width * grid_width
        };
        let mut recipe_id = format!("display_{target_id}");
        let mut ingredient_slots: Vec<Option<GenericIngredient<'_>>> = vec![None; grid_size];

        if is_cooking_window {
            if target_id < crafting_display_count
                || target_id >= crafting_display_count + cooking_display_count
            {
                return;
            }
            let cooking_recipe = &RECIPES_COOKING[target_id - crafting_display_count];
            let ((Some(WindowType::Furnace), CookingRecipeType::Smelting(recipe))
            | (Some(WindowType::BlastFurnace), CookingRecipeType::Blasting(recipe))
            | (Some(WindowType::Smoker), CookingRecipeType::Smoking(recipe))) =
                (window_type, cooking_recipe)
            else {
                return;
            };
            recipe.recipe_id.clone_into(&mut recipe_id);
            ingredient_slots[0] = Some(GenericIngredient::Vanilla(&recipe.ingredient));
        } else if target_id < crafting_display_count {
            // Crafting recipe
            let mut counter = 0usize;
            let recipe = RECIPES_CRAFTING.iter().find(|r| {
                if matches!(
                    r,
                    CraftingRecipeTypes::CraftingSpecial(_)
                        | CraftingRecipeTypes::CraftingDecoratedPot { .. }
                ) {
                    return false;
                }
                let found = counter == target_id;
                counter += 1;
                found
            });
            let Some(recipe) = recipe else { return };

            match recipe {
                CraftingRecipeTypes::CraftingShaped { pattern, key, .. } => {
                    for (row, row_str) in pattern.iter().enumerate() {
                        for (col, ch) in row_str.chars().enumerate() {
                            if ch != ' '
                                && let Some(ing) =
                                    key.iter().find_map(|(k, v)| (*k == ch).then_some(v))
                                && row * grid_width + col < grid_size
                            {
                                ingredient_slots[row * grid_width + col] =
                                    Some(GenericIngredient::Vanilla(ing));
                            }
                        }
                    }
                }
                CraftingRecipeTypes::CraftingShapeless { ingredients, .. } => {
                    for (i, ing) in ingredients.iter().enumerate().take(grid_size) {
                        ingredient_slots[i] = Some(GenericIngredient::Vanilla(ing));
                    }
                }
                CraftingRecipeTypes::CraftingTransmute {
                    input,
                    material,
                    material_count,
                    ..
                } => {
                    let needed_materials = usize::from(material_count.0.max(1));
                    if grid_size > needed_materials {
                        ingredient_slots[0] = Some(GenericIngredient::Vanilla(input));
                        for slot in ingredient_slots.iter_mut().skip(1).take(needed_materials) {
                            *slot = Some(GenericIngredient::Vanilla(material));
                        }
                    }
                }
                _ => return,
            }
        } else {
            if target_id < crafting_display_count + cooking_display_count {
                return;
            }
            let dynamic_id = target_id - crafting_display_count - cooking_display_count;
            let Some(DynamicRecipe::Crafting(crafting)) = dynamic_recipes.get(dynamic_id) else {
                return;
            };

            let (pumpkin_protocol::codec::recipe::OwnedCraftingRecipe::Shaped {
                recipe_id: id,
                ..
            }
            | pumpkin_protocol::codec::recipe::OwnedCraftingRecipe::Shapeless {
                recipe_id: id,
                ..
            }) = crafting;
            if let Some(id) = id {
                recipe_id.clone_from(id);
            }
            match crafting {
                pumpkin_protocol::codec::recipe::OwnedCraftingRecipe::Shaped {
                    pattern,
                    key,
                    ..
                } => {
                    for (row, row_str) in pattern.iter().enumerate() {
                        for (col, ch) in row_str.chars().enumerate() {
                            if ch != ' '
                                && let Some((_, ing)) = key.iter().find(|(k, _)| *k == ch)
                                && row * grid_width + col < grid_size
                            {
                                ingredient_slots[row * grid_width + col] =
                                    Some(GenericIngredient::Dynamic(ing));
                            }
                        }
                    }
                }

                pumpkin_protocol::codec::recipe::OwnedCraftingRecipe::Shapeless {
                    ingredients,
                    ..
                } => {
                    for (i, ing) in ingredients.iter().enumerate().take(grid_size) {
                        ingredient_slots[i] = Some(GenericIngredient::Dynamic(ing));
                    }
                }
            }
        }

        let mut click_event = PlayerRecipeBookClickEvent::new(player.clone(), recipe_id, use_max);
        if server
            .plugin_manager
            .has_handlers::<PlayerRecipeBookClickEvent>()
        {
            click_event.grid = ingredient_slots
                .iter()
                .map(|slot| {
                    slot.and_then(|ingredient| ingredient.example())
                        .map_or_else(|| ItemStack::EMPTY.clone(), |item| ItemStack::new(1, item))
                })
                .collect();
            click_event = server.plugin_manager.fire_blocking(server, click_event);
        }
        if click_event.cancelled {
            return;
        }
        let use_max = click_event.make_all;

        // Held until the end, so that nobody closes the menu while items go into it.
        let _held = HeldCalls::start(player);
        let mut screen_handler = screen_handler_arc
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !screen_handler.can_use(player.as_ref()) {
            return;
        }

        // Check if this exact recipe is already placed (determines stacking vs fresh fill).
        let recipe_matches = {
            let mut ok = true;
            for (idx, ing) in ingredient_slots.iter().enumerate() {
                let stack = crafting_inv.get_stack(idx);
                match ing {
                    None => {
                        if !stack.is_empty() {
                            ok = false;
                            break;
                        }
                    }
                    Some(ingredient) => {
                        if stack.is_empty() || !ingredient.match_item(stack.item) {
                            ok = false;
                            break;
                        }
                    }
                }
            }
            ok
        };

        // Read minimum count from occupied slots before clearing (needed for stacking).
        let current_min = if recipe_matches && !use_max {
            let mut min = u8::MAX;
            for (idx, ing) in ingredient_slots.iter().enumerate() {
                if ing.is_some() {
                    let stack = crafting_inv.get_stack(idx);
                    if !stack.is_empty() {
                        min = min.min(stack.item_count);
                    }
                }
            }
            if min == u8::MAX { 0 } else { min }
        } else {
            0
        };

        // Always clear the grid first, returning items to inventory.
        for i in 0..grid_size {
            let stack = crafting_inv.remove_stack(i);
            if !stack.is_empty() {
                player.inventory.offer(stack, false, player.as_ref());
            }
        }

        // Determine how many of each ingredient to place per slot.
        let active_ingredients: Vec<GenericIngredient<'_>> =
            ingredient_slots.iter().flatten().copied().collect();
        let amount_to_craft = if use_max {
            compute_biggest_craftable(&active_ingredients, &player.inventory)
        } else if recipe_matches {
            current_min.saturating_add(1)
        } else {
            1
        };

        if amount_to_craft == 0 {
            screen_handler.send_content_updates();
            return;
        }

        // Fill each grid slot with exactly `amount_to_craft` matching items.
        for (idx, ing) in ingredient_slots.iter().enumerate() {
            let Some(ingredient) = ing else { continue };
            let mut taken = take_n_ingredient(&player.inventory, ingredient, amount_to_craft);
            // Others can use the same furnace
            let placed = crafting_inv.update_stack(idx, &mut |stack| {
                let free = stack.is_empty() && !taken.is_empty();
                if free {
                    std::mem::swap(stack, &mut taken);
                }
                free
            });
            if placed {
                crafting_inv.mark_dirty();
            } else {
                player.inventory.offer(taken, false, player.as_ref());
            }
        }

        screen_handler.send_content_updates();
    }
}
