//! Sounds.

use crate::proto::patchbukkit::sound;

not_connected! {
    stop_sound(sound::StopSoundRequest) -> ();
    player_entity_play_sound(sound::PlayerEntityPlaySoundRequest) -> ();
    player_play_sound(sound::PlayerPlaySoundRequest) -> ();
}
