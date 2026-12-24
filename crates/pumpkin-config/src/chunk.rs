use std::{
    fs,
    path::{Path, PathBuf},
    str,
};

use crate::settings::{Describe, Effect, Field, Shape, choice};
use pumpkin_macros::Settings;
use serde::{Deserialize, Serialize};

/// Configuration for chunk storage format.
///
/// Supports `Anvil` (`.mca`), `Linear` (`.linear`), and `Pump` (`.pump`).
#[derive(Deserialize, Serialize, Clone, Default)]
#[serde(tag = "type")]
pub enum ChunkConfig {
    /// Standard Anvil chunk storage.
    #[serde(rename = "anvil")]
    Anvil(AnvilChunkConfig),
    /// Linear chunk storage format.
    #[serde(rename = "linear")]
    Linear,
    /// The server's own optimized world format.
    #[serde(rename = "pump")]
    #[default]
    Pump,
}

impl ChunkConfig {
    /// The format that most files of the world in `folder` have, with its name.
    #[must_use]
    pub fn of_world(folder: &Path) -> Option<(Self, &'static str)> {
        let folders = |folder: &Path| -> Vec<PathBuf> {
            let entries = fs::read_dir(folder).into_iter().flatten().flatten();
            entries.map(|entry| entry.path()).collect()
        };
        let mut dimensions = vec![folder.into(), folder.join("DIM-1"), folder.join("DIM1")];
        for namespace in folders(&folder.join("dimensions")) {
            dimensions.extend(folders(&namespace));
        }
        let mut counts = [0; 3];
        for file in dimensions
            .iter()
            .flat_map(|dimension| folders(&dimension.join("region")))
        {
            match file.extension().and_then(|extension| extension.to_str()) {
                Some("mca") => counts[0] += 1,
                Some("linear") => counts[1] += 1,
                Some("pump") => counts[2] += 1,
                _ => {}
            }
        }
        let most = counts.into_iter().max().filter(|count| *count > 0)?;
        Some(if counts[0] == most {
            (Self::Anvil(AnvilChunkConfig::of_vanilla()), "anvil")
        } else if counts[1] == most {
            (Self::Linear, "linear")
        } else {
            (Self::Pump, "pump")
        })
    }
}

impl AnvilChunkConfig {
    /// What vanilla writes, which every map and backup program can read.
    #[must_use]
    pub fn of_vanilla() -> Self {
        let mut config = Self::default();
        config.compression.algorithm = Compression::ZLib;
        config
    }
}

// The derive can't describe an enum that has settings of its own.
impl Describe for ChunkConfig {
    const IS_SECTION: bool = true;

    fn shape() -> Shape {
        #[derive(Deserialize)]
        #[serde(rename_all = "lowercase")]
        enum Format {
            Anvil,
            Linear,
            Pump,
        }
        let format = Field {
            name: "type",
            aliases: &[],
            description: "The format the chunks of all worlds are saved in. The next start converts \
                          the worlds, which can take a while. Make a backup before. If it is not \
                          set, the world keeps the format it has.",
            flatten: false,
            effect: Some(Effect::Restart),
            console: false,
            secret: false,
            multiline: false,
            range: None,
            choices: &[],
            shape: choice::<Format>(&[
                "The format of vanilla (.mca)",
                "The linear format (.linear)",
                "The own format of this server (.pump)",
            ]),
        };
        let mut fields = vec![format];
        if let Shape::Section(anvil) = AnvilChunkConfig::shape() {
            fields.extend(anvil);
        }
        Shape::Section(fields)
    }
}

// Spanner's internally tagged derive does not support newtype variants.
impl<'de> toml_spanner::FromToml<'de> for ChunkConfig {
    fn from_toml(
        ctx: &mut toml_spanner::Context<'de>,
        item: &toml_spanner::Item<'de>,
    ) -> Result<Self, toml_spanner::Failed> {
        let table = item.require_table(ctx)?;
        let tag = table
            .get("type")
            .ok_or_else(|| ctx.report_missing_field("type", item))?;
        match tag.require_string(ctx)?.to_ascii_lowercase().as_str() {
            "anvil" => AnvilChunkConfig::from_toml(ctx, item).map(Self::Anvil),
            "linear" => Ok(Self::Linear),
            "pump" => Ok(Self::Pump),
            _ => Err(ctx.report_unexpected_variant(&["anvil", "linear", "pump"], tag)),
        }
    }
}

/// Configuration for Anvil chunk storage.
#[derive(Deserialize, Serialize, Default, Clone, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct AnvilChunkConfig {
    /// Compression settings for chunk data.
    #[toml(default = Self::default().compression)]
    pub compression: ChunkCompression,
}

/// Compression settings for chunk data.
#[derive(Deserialize, Serialize, Clone, toml_spanner::Toml, Settings)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
#[setting(restart)]
pub struct ChunkCompression {
    /// How the chunks are compressed. Choose `ZLib` for a map or backup program that can't read
    /// the files. Chunks that are there already change when they are saved again.
    #[toml(default = Self::default().algorithm)]
    pub algorithm: Compression,
    /// How hard to compress, from 0 to 9. A higher value makes smaller files, and saving with
    /// `GZip` or `ZLib` takes longer.
    #[toml(default = Self::default().level)]
    #[setting(range = 0..=9)]
    pub level: u32,
}

impl Default for ChunkCompression {
    fn default() -> Self {
        Self {
            algorithm: Compression::LZ4,
            level: 6,
        }
    }
}

/// Compression algorithms for chunk data that the server can write.
#[derive(Deserialize, Serialize, Clone, Copy, toml_spanner::Toml, Settings)]
pub enum Compression {
    /// Vanilla can read it, but never writes it.
    GZip,
    /// What vanilla writes, unless it is told otherwise.
    ZLib,
    /// The fastest. Programs from before Minecraft 1.20.5 can't read it.
    LZ4,
}
