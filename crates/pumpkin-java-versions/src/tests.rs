use pumpkin_data::{
    Block,
    data_component::DataComponent,
    entity::EntityType,
    item::Item,
    packet::{clientbound, serverbound},
    potion::Potion,
};
use pumpkin_util::version::JavaMinecraftVersion;

use crate::{Change, Malformed, Phase, ToClient, from_client, ids, walk::Walk};

fn client() -> ToClient {
    ToClient::new(JavaMinecraftVersion::V_26_3).unwrap()
}

fn packet(id: i32, body: &[u8]) -> Vec<u8> {
    let mut walk = Walk::new(&[], true);
    walk.put_var(id);
    walk.out.extend_from_slice(body);
    walk.out
}

fn changed(client: &mut ToClient, id: i32, body: &[u8]) -> Vec<u8> {
    match client.change(Phase::Play, &packet(id, body)) {
        Ok(Change::To(packet)) => packet.to_vec(),
        other => panic!("{other:?}"),
    }
}

/// The numbers are from the reports of the data generator of 26.3: the last entry of each, so
/// that all before it count.
#[test]
fn ids_are_those_of_the_older_registries() {
    let last_state = Block::FIREFLY_BUSH.default_state.id.as_u16();
    assert_eq!(ids::old_state(last_state.into()), 35722);
    assert_eq!(ids::ITEM.old(Item::OMINOUS_BOTTLE.id.into()), Some(1657));
    assert_eq!(
        ids::ENTITY.old(EntityType::FISHING_BOBBER.id.into()),
        Some(160)
    );
}

fn stack(item: &Item, long: bool) -> Vec<u8> {
    let mut walk = Walk::new(&[], true);
    walk.put_var(3);
    walk.put_var(item.id.into());
    // One component, the damage, and none that is removed.
    walk.out.extend_from_slice(&[1, 0]);
    walk.put_var(DataComponent::Damage.to_id().into());
    walk.out
        .extend_from_slice(if long { &[1, 7] } else { &[7] });
    walk.out
}

#[test]
fn a_replaced_potion_comes_back_as_itself() {
    let potion = |long: bool| {
        let contents = [1, Potion::FREEZING.id, 0, 0, 0];
        let mut walk = Walk::new(&[], true);
        walk.put_var(1);
        walk.put_var(Item::TIPPED_ARROW.id.into());
        walk.out.extend_from_slice(&[1, 0]);
        walk.put_var(DataComponent::PotionContents.to_id().into());
        if long {
            walk.put_var(contents.len() as i32);
        }
        walk.out.extend_from_slice(&contents);
        walk.out
    };
    let shown = changed(
        &mut client(),
        clientbound::play::SET_CURSOR_ITEM.0,
        &potion(false),
    );
    let mut walk = Walk::new(&shown, false);
    walk.var().unwrap();
    walk.copy_var().unwrap();
    walk.copy_var().unwrap();
    assert_eq!(walk.input[..2], [2, 0]);
    walk.copy(2).unwrap();
    let (contents, data) = walk.input[1..].split_at(5);
    let slowness = ids::POTION.old(Potion::SLOWNESS.id.into()).unwrap() as u8;
    assert_eq!(contents, [1, slowness, 0, 0, 0]);

    // A creative player sends each component with its length.
    walk.out.extend_from_slice(&[walk.input[0], 5]);
    walk.out.extend_from_slice(contents);
    walk.out.push(data[0]);
    walk.put_var(data.len() as i32 - 1);
    walk.out.extend_from_slice(&data[1..]);
    let back = from_client(
        JavaMinecraftVersion::V_26_3,
        serverbound::play::SET_CREATIVE_MODE_SLOT.0,
        &[&[0, 36], &walk.out[..]].concat(),
    );
    let expected = [vec![0, 36], potion(true)].concat();
    assert_eq!(back, Ok(Change::To(expected.into())));
}

#[test]
fn a_replaced_item_comes_back_as_itself() {
    let sent = changed(
        &mut client(),
        clientbound::play::SET_CURSOR_ITEM.0,
        &stack(&Item::ICICLE, false),
    );
    let mut walk = Walk::new(&sent, false);
    assert_eq!(walk.var(), Some(clientbound::play::SET_CURSOR_ITEM.0 - 1));
    let shown = walk.input.to_vec();
    let text = String::from_utf8_lossy(&shown);
    assert!(text.contains("Icicle"), "{text}");

    // A creative player sends each component with its length.
    let mut walk = Walk::new(&shown, false);
    let mut body = vec![0, 36];
    let mut copy = Walk::new(&[], false);
    copy.put_var(walk.var().unwrap());
    let old = walk.var().unwrap();
    assert_eq!(
        ids::ITEM.current(old),
        Some(Item::POINTED_DRIPSTONE.id.into())
    );
    copy.put_var(old);
    let (added, removed) = (walk.var().unwrap(), walk.var().unwrap());
    assert_eq!((added, removed), (3, 0));
    copy.put_var(added);
    copy.put_var(removed);
    copy.out.extend([walk.input[0], 1, walk.input[1]]);
    // The two that are left are a compound each.
    let rest = &walk.input[2..];
    let second = (1..rest.len())
        .find(|at| rest[at - 1] == 0 && rest[*at] == DataComponent::ItemName.to_id())
        .unwrap();
    for part in [&rest[..second], &rest[second..]] {
        copy.out.push(part[0]);
        copy.put_var(part.len() as i32 - 1);
        copy.out.extend_from_slice(&part[1..]);
    }
    body.extend(copy.out);
    let back = from_client(
        JavaMinecraftVersion::V_26_3,
        serverbound::play::SET_CREATIVE_MODE_SLOT.0,
        &body,
    );
    let expected = [vec![0, 36], stack(&Item::ICICLE, true)].concat();
    assert_eq!(back, Ok(Change::To(expected.into())));
}

/// Each block has its biome now, each cube with an edge of four had one before.
#[test]
fn a_chunk_has_a_biome_for_each_cube() {
    // The upper half of the section, y from 8 on, is biome 9, the lower one biome 5.
    let chunk = |biomes: &[u8]| {
        let mut chunk = vec![0; 8 + 1];
        let section = [&[0; 4 + 2], biomes].concat();
        let mut length = Walk::new(&[], true);
        length.put_var(section.len() as i32);
        chunk.extend(length.out);
        chunk.extend(section);
        // No block entity.
        chunk.push(0);
        chunk
    };
    let id = clientbound::play::LEVEL_CHUNK_WITH_LIGHT.0;
    let now = [&[1, 2, 5, 9][..], &[0; 256], &[0xFF; 256]].concat();
    let before = [&[1, 2, 5, 9, 0xFF, 0xFF, 0xFF, 0xFF][..], &[0; 4]].concat();
    assert_eq!(
        changed(&mut client(), id, &chunk(&now)),
        packet(id - 1, &chunk(&before))
    );
}

/// The type of an entity decides how its data is read.
#[test]
fn a_zombie_has_no_freezing_in_its_data() {
    const ENTITY: i32 = 7;
    let mut client = client();
    let mut spawn = Walk::new(&[], true);
    spawn.put_var(ENTITY);
    spawn.out.extend_from_slice(&[0; 16]);
    spawn.put_var(EntityType::ZOMBIE_VILLAGER.id.into());
    // Position, no motion, rotations, data.
    spawn.out.extend_from_slice(&[0; 24 + 1 + 3 + 1]);
    changed(&mut client, clientbound::play::ADD_ENTITY.0, &spawn.out);

    let data = [
        ENTITY as u8,
        18,
        8,
        1,
        19,
        8,
        1,
        20,
        8,
        0,
        21,
        18,
        2,
        3,
        4,
        0xFF,
    ];
    let id = clientbound::play::SET_ENTITY_DATA.0;
    assert_eq!(
        changed(&mut client, id, &data),
        packet(
            id - 1,
            &[ENTITY as u8, 18, 8, 1, 19, 8, 0, 20, 18, 2, 3, 4, 0xFF]
        )
    );

    // A respawn in the same dimension keeps the entities.
    let before = changed(&mut client, id, &data);
    let mut respawn = Walk::new(&[], true);
    respawn.put_var(0);
    respawn.put_str("minecraft:overworld");
    respawn.out.extend_from_slice(&[0; 32]);
    changed(&mut client, clientbound::play::RESPAWN.0, &respawn.out);
    assert_eq!(changed(&mut client, id, &data), before);
}

/// The new version has the head in the packet of the position.
#[test]
fn the_head_turns_after_a_position() {
    let mut client = client();
    let mut sync = vec![7, 0];
    sync.extend_from_slice(&[0; 24 + 8]);
    sync.extend_from_slice(&(-90f32).to_be_bytes());
    sync.push(1);
    changed(
        &mut client,
        clientbound::play::ENTITY_POSITION_SYNC.0,
        &sync,
    );
    let head = packet(clientbound::play::ROTATE_HEAD.0 - 1, &[7, 0xC0]);
    assert_eq!(client.following(), Some(head.into()));
    assert_eq!(client.following(), None);
}

/// Java writes a zero character in a name as two bytes that are no UTF-8.
#[test]
fn a_tag_can_have_any_name() {
    let id = clientbound::play::SYSTEM_CHAT.0;
    let body = [10, 1, 0, 2, 0xC0, 0x80, 7, 0, 0];
    assert_eq!(changed(&mut client(), id, &body), packet(id - 1, &body));
}

/// Whatever a client sends, it can neither stop the server nor make it reserve memory.
#[test]
fn a_cut_or_nested_packet_is_malformed() {
    let creative = serverbound::play::SET_CREATIVE_MODE_SLOT.0;
    let from = |body: &[u8]| from_client(JavaMinecraftVersion::V_26_3, creative, body);
    let whole = [vec![0, 36], stack(&Item::DIAMOND_BLOCK, true)].concat();
    assert!(from(&whole).is_ok());
    for length in 0..whole.len() {
        assert_eq!(from(&whole[..length]), Err(Malformed), "{length}");
    }

    // Bundles in bundles, few enough and far more than fit on the stack.
    let bundle = DataComponent::BundleContents.to_id().into();
    let bundle = ids::COMPONENT.exact(bundle).unwrap() as u8;
    let nested = |depth: u32| {
        let mut value = vec![0];
        for _ in 0..depth {
            value = [&[1, 1, 1, 1, 0, bundle], &value[..]].concat();
        }
        let mut packet = Walk::new(&[], true);
        packet.out.extend_from_slice(&[0, 36, 1, 1, 1, 0, bundle]);
        packet.put_var(value.len() as i32);
        packet.out.extend(value);
        packet.out
    };
    assert!(from(&nested(20)).is_ok());
    assert_eq!(from(&nested(3000)), Err(Malformed));

    // More components than an item can have.
    let unbreakable = DataComponent::Unbreakable.to_id().into();
    let mut packet = Walk::new(&[], true);
    packet.out.extend_from_slice(&[0, 36, 1, 1]);
    packet.put_var(100_000);
    packet.out.push(0);
    for _ in 0..100_000 {
        packet.put_var(unbreakable);
        packet.out.push(0);
    }
    assert_eq!(from(&packet.out), Err(Malformed));

    // The same with effects behind effects.
    let potion = DataComponent::PotionContents.to_id().into();
    let potion = ids::COMPONENT.exact(potion).unwrap() as u8;
    let mut value = vec![0, 0, 1, 0];
    value.extend([0, 0, 0, 0, 0, 1].repeat(100_000));
    let mut packet = Walk::new(&[], true);
    packet.out.extend_from_slice(&[0, 36, 1, 1, 1, 0, potion]);
    packet.put_var(value.len() as i32);
    packet.out.extend(value);
    assert_eq!(from(&packet.out), Err(Malformed));
}
