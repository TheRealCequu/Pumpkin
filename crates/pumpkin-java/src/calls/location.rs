//! Where players and entities are.

use crate::{
    calls,
    host::{
        access::{Access, claim_entity},
        ffi::CallResult,
    },
    proto::patchbukkit::common,
};

pub fn get_location(request: common::Uuid) -> CallResult<common::Location> {
    let claimed = claim_entity(calls::id(Some(&request))?, Access::Read)?;
    let entity = claimed.get_entity();
    let position = entity.pos.load();
    Ok(common::Location {
        world: Some(common::World {
            uuid: Some(entity.world.load().uuid.into()),
        }),
        position: Some(common::Vec3 {
            x: position.x,
            y: position.y,
            z: position.z,
        }),
        yaw: entity.yaw.load(),
        pitch: entity.pitch.load(),
    })
}
