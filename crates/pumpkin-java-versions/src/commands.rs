//! The command tree, whose argument types 26.3 has in another order and partly with other values.

use pumpkin_data::command_registry::{argument_type as current, suggestion_type};

use crate::walk::{Read, Walk};

const KIND: u8 = 3;
const LITERAL: u8 = 1;
const ARGUMENT: u8 = 2;
const HAS_REDIRECT: u8 = 8;
const HAS_SUGGESTIONS: u8 = 16;

const HAS_MIN: u8 = 1;
const HAS_MAX: u8 = 2;

/// What follows an argument type in the current version.
enum Values {
    Nothing,
    /// The limits of a number with this many bytes.
    Limits(usize),
    /// Limits again, but 26.3 has only the smallest one, always.
    Smallest,
    /// One byte that is the same in both.
    Flags,
    /// Nothing in 26.3.
    LaterFlag,
    /// Nothing in 26.3.
    LaterNumber,
    Registry,
    /// The kind of string that 26.3 has as a value.
    String(i32),
}

/// The id of an argument type in 26.3.
const fn argument(id: i32) -> Option<(i32, Values)> {
    use Values::{Flags, LaterFlag, LaterNumber, Limits, Nothing, Registry, Smallest, String};
    Some(match id {
        current::BOOL => (0, Nothing),
        current::FLOAT => (1, Limits(4)),
        current::DOUBLE => (2, Limits(8)),
        current::INTEGER => (3, Limits(4)),
        current::LONG => (4, Limits(8)),
        current::WORD => (5, String(0)),
        current::QUOTED_STRING => (5, String(1)),
        current::GREEDY_STRING => (5, String(2)),
        current::ENTITY => (6, Flags),
        current::GAME_PROFILE => (7, Nothing),
        current::BLOCK_POS => (8, Nothing),
        current::COLUMN_POS => (9, Nothing),
        current::VEC3 => (10, LaterFlag),
        current::VEC2 => (11, LaterFlag),
        current::BLOCK_STATE => (12, Nothing),
        current::BLOCK_PREDICATE => (13, Nothing),
        current::ITEM_STACK => (14, Nothing),
        current::ITEM_PREDICATE => (15, Nothing),
        current::TEAM_COLOR => (16, Nothing),
        current::HEX_COLOR => (17, Nothing),
        current::COMPONENT => (18, Nothing),
        current::STYLE => (19, Nothing),
        current::MESSAGE => (20, Nothing),
        current::NBT_COMPOUND_TAG => (21, Nothing),
        current::NBT_TAG => (22, Nothing),
        current::NBT_PATH => (23, Nothing),
        current::OBJECTIVE => (24, Nothing),
        current::OBJECTIVE_CRITERIA => (25, Nothing),
        current::OPERATION => (26, Nothing),
        current::PARTICLE => (27, Nothing),
        current::ANGLE => (28, Nothing),
        current::ROTATION => (29, Nothing),
        current::SCOREBOARD_SLOT => (30, Nothing),
        current::SCORE_HOLDER => (31, Flags),
        current::SWIZZLE => (32, Nothing),
        current::TEAM => (33, Nothing),
        current::ITEM_SLOT => (34, Nothing),
        current::ITEM_SLOTS => (35, Nothing),
        current::RESOURCE_LOCATION => (36, Nothing),
        current::FUNCTION => (37, Nothing),
        current::ENTITY_ANCHOR => (38, Nothing),
        current::INT_RANGE => (39, Nothing),
        current::FLOAT_RANGE => (40, Nothing),
        current::DIMENSION => (41, Nothing),
        current::GAMEMODE => (42, Nothing),
        current::TIME => (43, Smallest),
        // 26.3 has the type for a key of a registry apart from the one for an entry of it. The
        // former does not refuse a name that the client does not know.
        current::RESOURCE_OR_TAG => (45, Registry),
        current::RESOURCE => (47, Registry),
        current::RESOURCE_SELECTOR => (48, Registry),
        current::TEMPLATE_MIRROR => (49, Nothing),
        current::TEMPLATE_ROTATION => (50, Nothing),
        current::HEIGHTMAP => (51, Nothing),
        current::LOOT_TABLE => (52, LaterNumber),
        current::LOOT_PREDICATE => (53, LaterNumber),
        current::LOOT_MODIFIER => (54, LaterNumber),
        current::CONTEXT_FLOAT_PROVIDER => (55, LaterNumber),
        current::CONTEXT_INT_PROVIDER => (56, LaterNumber),
        current::SLOT_SOURCE => (57, LaterNumber),
        current::DIALOG => (58, Nothing),
        current::FEATURE => (59, Nothing),
        current::SWING_ANIMATION => (60, Nothing),
        current::UUID => (61, Nothing),
        _ => return None,
    })
}

/// Rewrites the nodes. What follows them, the number of the root, stays.
pub fn tree(walk: &mut Walk) -> Read {
    for _ in 0..walk.copy_var()? {
        node(walk)?;
    }
    Some(())
}

fn node(walk: &mut Walk) -> Read {
    let flags = walk.array::<1>()?[0];
    walk.out.push(flags);
    for _ in 0..walk.copy_var()? {
        walk.copy_var()?;
    }
    if flags & HAS_REDIRECT != 0 {
        walk.copy_var()?;
    }
    if matches!(flags & KIND, LITERAL | ARGUMENT) {
        let name = walk.str()?;
        walk.put_str(name);
    }
    if flags & KIND == ARGUMENT {
        let id = walk.var()?;
        let (id, values) = argument(id)?;
        walk.put_var(id);
        copy_values(walk, &values)?;
        if flags & HAS_SUGGESTIONS != 0 {
            let suggestions = match walk.var()? {
                suggestion_type::ASK_SERVER => "ask_server",
                suggestion_type::AVAILABLE_SOUNDS => "available_sounds",
                suggestion_type::SUMMONABLE_ENTITIES => "summonable_entities",
                suggestion_type::POST_EFFECTS => "post_effects",
                _ => return None,
            };
            walk.put_str(&format!("minecraft:{suggestions}"));
        }
    }
    Some(())
}

fn copy_values(walk: &mut Walk, values: &Values) -> Read {
    match values {
        Values::Nothing => {}
        Values::Limits(size) => {
            let flags = walk.array::<1>()?[0];
            walk.out.push(flags);
            for limit in [HAS_MIN, HAS_MAX] {
                if flags & limit != 0 {
                    walk.copy(*size)?;
                }
            }
        }
        Values::Smallest => {
            let flags = walk.array::<1>()?[0];
            let smallest = if flags & HAS_MIN != 0 {
                walk.array()?
            } else {
                [0; 4]
            };
            if flags & HAS_MAX != 0 {
                walk.take(4)?;
            }
            walk.out.extend_from_slice(&smallest);
        }
        Values::Flags => walk.copy(1)?,
        Values::LaterFlag => {
            walk.take(1)?;
        }
        Values::LaterNumber => {
            walk.var()?;
        }
        Values::Registry => {
            let name = walk.str()?;
            walk.put_str(name);
        }
        Values::String(kind) => walk.put_var(*kind),
    }
    Some(())
}
