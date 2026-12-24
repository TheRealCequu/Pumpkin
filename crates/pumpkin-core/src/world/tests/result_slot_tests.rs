//! Nobody gets a result without paying for it, or pays for more than they get.

use std::sync::Arc;

use pumpkin_data::{item::Item, item_stack::ItemStack};
use pumpkin_inventory::{
    SimpleInventory, anvil::anvil_screen_handler::AnvilScreenHandler,
    screen_handler::ScreenHandler, stonecutter_screen_handler::StonecutterScreenHandler,
};
use pumpkin_protocol::java::server::play::SlotActionType;

use super::client_input_tests::{TestResult, fixture};

fn cursor(menu: &dyn ScreenHandler) -> ItemStack {
    menu.get_behaviour().cursor_stack.lock().unwrap().clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_crafting_grid_gives_no_result() -> TestResult {
    let fixture = fixture().await?;
    let player = &fixture.player;
    let menu = player.current_screen_handler.lock().unwrap().clone();
    {
        let mut menu = menu.lock().unwrap();
        menu.get_behaviour().slots[1].set_stack(ItemStack::new(1, &Item::GOLD_BLOCK));
        menu.send_content_updates();
        let result = menu.get_behaviour().slots[0].get_cloned_stack();
        assert_eq!((result.item, result.item_count), (&Item::GOLD_INGOT, 9));
    }
    player.on_handled_screen_closed();
    let mut menu = menu.lock().unwrap();
    for mode in [SlotActionType::Pickup, SlotActionType::QuickMove] {
        menu.on_slot_click(0, 0, mode, player.as_ref());
    }
    assert!(cursor(&*menu).is_empty());
    let inventory = player.inventory();
    assert_eq!(inventory.count_item(&Item::GOLD_BLOCK), 1);
    assert_eq!(inventory.count_item(&Item::GOLD_INGOT), 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_right_click_takes_the_whole_result() -> TestResult {
    let fixture = fixture().await?;
    let player = &fixture.player;
    player.set_experience_level(5, true);

    let mut anvil =
        AnvilScreenHandler::new(1, &player.inventory, Arc::new(SimpleInventory::new(3)));
    anvil.get_behaviour().slots[0].set_stack(ItemStack::new(64, &Item::DIRT));
    anvil.set_item_name("Earth", false);
    anvil.on_slot_click(2, 1, SlotActionType::Pickup, player.as_ref());
    assert_eq!(cursor(&anvil).item_count, 64);

    let mut stonecutter = StonecutterScreenHandler::new(1, &player.inventory, None);
    stonecutter.get_behaviour().slots[0].set_stack(ItemStack::new(1, &Item::STONE));
    let recipe = (0..64)
        .find(|recipe| {
            stonecutter.on_button_click(player.as_ref(), *recipe)
                && stonecutter.get_behaviour().slots[1]
                    .get_cloned_stack()
                    .item_count
                    == 2
        })
        .ok_or("no slabs")?;
    stonecutter.on_slot_click(1, 1, SlotActionType::Pickup, player.as_ref());
    assert_eq!(cursor(&stonecutter).item_count, 2, "recipe {recipe}");
    Ok(())
}
