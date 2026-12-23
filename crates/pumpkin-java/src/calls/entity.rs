//! Entities that are no players.

use crate::proto::patchbukkit::{common, entity};

not_connected! {
    get_entity_health(common::Uuid) -> entity::EntityHealthResponse;
    get_entity_id(common::Uuid) -> entity::GetEntityIdResponse;
    get_entity_uuid(entity::GetEntityUuidRequest) -> entity::GetEntityUuidResponse;
    set_entity_health(entity::SetEntityHealthRequest) -> ();
    damage_entity(entity::DamageEntityRequest) -> ();
    get_entity_velocity(common::Uuid) -> entity::EntityVelocityResponse;
    set_entity_velocity(entity::SetEntityVelocityRequest) -> ();
    set_entity_pose(entity::SetEntityPoseRequest) -> ();
    teleport_entity(entity::TeleportEntityRequest) -> ();
    remove_entity(common::Uuid) -> ();
    is_on_ground(common::Uuid) -> entity::IsOnGroundResponse;
    get_entity_info(entity::GetEntityInfoRequest) -> entity::EntityInfoResponse;
    get_potion_effects(common::Uuid) -> entity::GetPotionEffectsResponse;
    add_potion_effect(entity::AddPotionEffectRequest) -> ();
    remove_potion_effect(entity::RemovePotionEffectRequest) -> ();
    clear_potion_effects(common::Uuid) -> ();
    get_entity_attribute(entity::GetEntityAttributeRequest) -> entity::GetEntityAttributeResponse;
    set_entity_attribute_base(entity::SetEntityAttributeBaseRequest) -> ();
    modify_entity_attribute_modifier(entity::ModifyEntityAttributeModifierRequest) -> ();
    set_entity_absorption(entity::SetEntityAbsorptionRequest) -> ();
    get_entity_metadata(common::Uuid) -> entity::EntityMetadataResponse;
    set_entity_metadata(entity::SetEntityMetadataRequest) -> ();
    modify_scoreboard_tag(entity::ModifyScoreboardTagRequest) -> ();
    get_entity_passengers(common::Uuid) -> entity::EntityPassengersResponse;
    modify_entity_passenger(entity::ModifyEntityPassengerRequest) -> ();
    swing_entity_hand(entity::SwingHandRequest) -> ();
}
