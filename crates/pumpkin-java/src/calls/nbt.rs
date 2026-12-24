//! NBT between the server and Java, in the format of a file.

use std::io::Cursor;

use pumpkin_nbt::{Nbt, compound::NbtCompound, deserializer::NbtReadHelperJava};

use crate::host::ffi::CallResult;

pub fn to_java(nbt: NbtCompound) -> Vec<u8> {
    Nbt::new(String::new(), nbt).write().to_vec()
}

pub fn from_java(bytes: &[u8]) -> CallResult<NbtCompound> {
    if bytes.is_empty() {
        return Ok(NbtCompound::new());
    }
    Nbt::read(&mut NbtReadHelperJava::new(Cursor::new(bytes)))
        .map(|nbt| nbt.root_tag)
        .map_err(|error| format!("the NBT can't be read: {error}").into())
}
