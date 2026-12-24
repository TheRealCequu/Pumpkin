//! The commands that the client knows.

use pumpkin_data::command_registry::{argument_type as parser, suggestion_type};
use pumpkin_protocol::ser::{NetworkReadExt, NetworkReadSliceExt, ReadingError};

const KIND: u8 = 3;
const LITERAL: u8 = 1;
const ARGUMENT: u8 = 2;
const HAS_REDIRECT: u8 = 8;
const HAS_SUGGESTIONS: u8 = 16;

/// The names after the slash. Reads the whole packet as a client does, up to its last byte.
pub fn read_names(mut read: &[u8]) -> Result<Vec<String>, ReadingError> {
    let mut names = Vec::new();
    let mut children = Vec::new();
    for _ in 0..read.get_var_int()?.0 {
        let flags = read.get_u8()?;
        let mut own = Vec::new();
        for _ in 0..read.get_var_int()?.0 {
            own.push(read.get_var_int()?.0 as usize);
        }
        if flags & HAS_REDIRECT != 0 {
            own.push(read.get_var_int()?.0 as usize);
        }
        children.push(own);
        names.push(match flags & KIND {
            LITERAL | ARGUMENT => read.get_str()?.to_string(),
            _ => String::new(),
        });
        if flags & KIND == ARGUMENT {
            skip_parser(&mut read)?;
            if flags & HAS_SUGGESTIONS != 0 && read.get_var_int()?.0 == suggestion_type::LITERAL {
                for _ in 0..read.get_var_int()?.0 {
                    read.get_str_borrowed()?;
                }
            }
        }
    }
    let root = read.get_var_int()?.0 as usize;
    if !read.is_empty() || children.iter().flatten().any(|child| *child >= names.len()) {
        return Err(ReadingError::Message("the tree is broken".into()));
    }
    let root = children
        .get(root)
        .ok_or_else(|| ReadingError::Message("there is no root".into()))?;
    Ok(root.iter().map(|child| names[*child].clone()).collect())
}

fn skip_parser(read: &mut &[u8]) -> Result<(), ReadingError> {
    let bounds = |read: &mut &[u8], size: usize| {
        let bounds = (read.get_u8()? & 3).count_ones() as usize;
        read.read_slice_borrowed(bounds * size).map(|_| ())
    };
    match read.get_var_int()?.0 {
        parser::FLOAT | parser::INTEGER | parser::TIME => bounds(read, 4)?,
        parser::DOUBLE | parser::LONG => bounds(read, 8)?,
        parser::ENTITY | parser::SCORE_HOLDER | parser::VEC2 | parser::VEC3 => {
            read.get_u8()?;
        }
        parser::RESOURCE | parser::RESOURCE_OR_TAG | parser::RESOURCE_SELECTOR => {
            read.get_str_borrowed()?;
        }
        parser::LOOT_TABLE
        | parser::LOOT_PREDICATE
        | parser::LOOT_MODIFIER
        | parser::CONTEXT_FLOAT_PROVIDER
        | parser::CONTEXT_INT_PROVIDER
        | parser::SLOT_SOURCE => {
            read.get_var_int()?;
        }
        _ => {}
    }
    Ok(())
}
