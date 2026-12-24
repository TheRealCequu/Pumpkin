#[allow(clippy::wildcard_imports)]
use super::*;

impl JavaClient {
    pub fn handle_jigsaw_generate(
        &self,
        server: &Server,
        player: &Arc<Player>,
        generate: &SJigsawGenerate,
    ) {
        if !player.can_use_game_master_blocks() || !Self::may_use_command(server, player, "place") {
            return;
        }
        let pos = generate.pos;
        if let Some(block_entity) = player.world().get_block_entity(&pos)
            && let Some(jigsaw_block) = block_entity.as_any().downcast_ref::<JigsawBlockEntity>()
        {
            jigsaw_block.generate(&player.world(), generate.levels.0, generate.keep_jigsaws);
        }
    }
}
