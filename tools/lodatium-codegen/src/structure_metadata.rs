use heck::ToPascalCase;
use proc_macro2::TokenStream;
use quote::quote;
use rayon::prelude::*;
use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
};

use crate::blob::Blob;
use crate::write_generated_bytes;

struct ParsedJigsaw {
    pos: [i32; 3],
    name: String,
    target: String,
    pool: String,
    final_state: String,
    joint: String,
    facing: String,
    up: String,
    selection_priority: i32,
    placement_priority: i32,
}

struct ParsedTemplate {
    id: String,
    size: [i32; 3],
    jigsaws: Vec<ParsedJigsaw>,
}

fn collect_nbt_files(dir: &Path, prefix: &str, files: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            let next_prefix = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            collect_nbt_files(&path, &next_prefix, files);
        } else if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("nbt"))
        {
            let stem = path.file_stem().unwrap().to_string_lossy();
            let template_id = if prefix.is_empty() {
                stem.to_string()
            } else {
                format!("{prefix}/{stem}")
            };
            files.push((template_id, path));
        }
    }
}

fn parse_template_nbt(id: String, path: &Path) -> Option<ParsedTemplate> {
    let bytes = fs::read(path).ok()?;
    let mut cursor = Cursor::new(bytes);
    let compound = lodatium_nbt::nbt_compress::read_gzip_compound_tag(&mut cursor).ok()?;

    // 1. size
    let size_list = compound.get_list("size")?;
    if size_list.len() != 3 {
        return None;
    }
    let size_x = size_list[0].extract_int()?;
    let size_y = size_list[1].extract_int()?;
    let size_z = size_list[2].extract_int()?;
    let size = [size_x, size_y, size_z];

    // 2. palette
    let palette_list = if let Some(p) = compound.get_list("palette") {
        p
    } else if let Some(p_list) = compound.get_list("palettes") {
        let first = p_list.first()?;
        if let lodatium_nbt::tag::NbtTag::List(list) = first {
            list
        } else {
            return None;
        }
    } else {
        return None;
    };

    struct PaletteEntryInfo {
        is_jigsaw: bool,
        facing: String,
        up: String,
    }

    let mut palette_entries = Vec::new();
    for tag in palette_list {
        let lodatium_nbt::tag::NbtTag::Compound(entry) = tag else {
            palette_entries.push(PaletteEntryInfo {
                is_jigsaw: false,
                facing: "north".to_string(),
                up: "up".to_string(),
            });
            continue;
        };

        let block_name = entry
            .get_string("id")
            .or_else(|| entry.get_string("Name"))
            .unwrap_or_default();
        let is_jigsaw = block_name == "minecraft:jigsaw";

        let (facing, up) = if is_jigsaw {
            let orientation = entry
                .get_compound("properties")
                .or_else(|| entry.get_compound("Properties"))
                .and_then(|p| p.get_string("orientation"));
            if let Some(orientation) = orientation {
                let mut parts = orientation.split('_');
                let f = parts.next().unwrap_or("north").to_string();
                let u = parts.next().unwrap_or("up").to_string();
                (f, u)
            } else {
                ("north".to_string(), "up".to_string())
            }
        } else {
            ("north".to_string(), "up".to_string())
        };

        palette_entries.push(PaletteEntryInfo {
            is_jigsaw,
            facing,
            up,
        });
    }

    // 3. blocks
    let mut jigsaws = Vec::new();
    if let Some(blocks_list) = compound.get_list("blocks") {
        for tag in blocks_list {
            let lodatium_nbt::tag::NbtTag::Compound(b) = tag else {
                continue;
            };
            let state_idx = b
                .get_int("state")
                .or_else(|| b.get("state").and_then(|s| s.extract_int()))
                .unwrap_or(-1) as usize;
            if state_idx >= palette_entries.len() || !palette_entries[state_idx].is_jigsaw {
                continue;
            }

            let Some(pos_list) = b.get_list("pos") else {
                continue;
            };
            if pos_list.len() != 3 {
                continue;
            }
            let px = pos_list[0].extract_int().unwrap_or(0);
            let py = pos_list[1].extract_int().unwrap_or(0);
            let pz = pos_list[2].extract_int().unwrap_or(0);

            let nbt = b.get_compound("nbt");
            let name = nbt
                .and_then(|n| n.get_string("name"))
                .unwrap_or_default()
                .to_string();
            let target = nbt
                .and_then(|n| n.get_string("target"))
                .unwrap_or_default()
                .to_string();
            let pool = nbt
                .and_then(|n| n.get_string("pool"))
                .unwrap_or_default()
                .to_string();
            let final_state = nbt
                .and_then(|n| n.get_string("final_state"))
                .unwrap_or_default()
                .to_string();
            let joint = nbt
                .and_then(|n| n.get_string("joint"))
                .unwrap_or_default()
                .to_string();
            let selection_priority = nbt
                .and_then(|n| n.get_int("selection_priority"))
                .unwrap_or(0);
            let placement_priority = nbt
                .and_then(|n| n.get_int("placement_priority"))
                .unwrap_or(0);

            let pal = &palette_entries[state_idx];

            jigsaws.push(ParsedJigsaw {
                pos: [px, py, pz],
                name,
                target,
                pool,
                final_state,
                joint,
                facing: pal.facing.clone(),
                up: pal.up.clone(),
                selection_priority,
                placement_priority,
            });
        }
    }

    Some(ParsedTemplate { id, size, jigsaws })
}

/// The position of a direction in the generated `DIRECTIONS`.
fn direction_id(dir: &str) -> u8 {
    match dir {
        "down" => 0,
        "up" => 1,
        "south" => 3,
        "west" => 4,
        "east" => 5,
        _ => 2,
    }
}

pub fn build() -> TokenStream {
    println!("cargo:rerun-if-changed=../../assets/datapack/data/minecraft/structure");

    let root_dir = Path::new("../../assets/datapack/data/minecraft/structure");
    let mut files = Vec::new();
    collect_nbt_files(root_dir, "", &mut files);

    let mut parsed_templates: Vec<ParsedTemplate> = files
        .par_iter()
        .filter_map(|(id, path)| parse_template_nbt(id.clone(), path))
        .collect();

    parsed_templates.sort_by(|a, b| a.id.cmp(&b.id));

    let mut blob = Blob::default();
    let mut offsets = Vec::new();
    let mut by_id_entries = Vec::new();
    let mut all_names = Vec::new();

    for (i, tmpl) in parsed_templates.iter().enumerate() {
        offsets.push(blob.0.len());
        for coordinate in tmpl.size {
            blob.i32(coordinate);
        }
        blob.len(tmpl.jigsaws.len());
        for jigsaw in &tmpl.jigsaws {
            for coordinate in jigsaw.pos {
                blob.i32(coordinate);
            }
            blob.str(&jigsaw.name);
            blob.str(&jigsaw.target);
            blob.str(&jigsaw.pool);
            blob.str(&jigsaw.final_state);
            blob.u8(u8::from(jigsaw.joint == "aligned"));
            blob.u8(direction_id(&jigsaw.facing));
            blob.u8(direction_id(&jigsaw.up));
            blob.i32(jigsaw.selection_priority);
            blob.i32(jigsaw.placement_priority);
        }

        let id_str = &tmpl.id;
        by_id_entries.push(quote! {
            #id_str => #i,
        });
        all_names.push(format!("minecraft:{id_str}"));
    }
    write_generated_bytes(&blob.0, "structure_metadata.bin");
    let data_len = parsed_templates.len();

    quote! {
        /* This file is generated. Do not edit manually. */

        use std::sync::OnceLock;

        use lodatium_util::BlockDirection;

        use crate::blob::Reader;

        #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
        pub enum StaticJigsawJointType {
            #[default]
            Rollable,
            Aligned,
        }

        #[derive(Clone, Debug, PartialEq, Eq)]
        pub struct StaticJigsawBlock {
            pub pos: [i32; 3],
            pub name: &'static str,
            pub target: &'static str,
            pub pool: &'static str,
            pub final_state: &'static str,
            pub joint: StaticJigsawJointType,
            pub facing: BlockDirection,
            pub up: BlockDirection,
            pub selection_priority: i32,
            pub placement_priority: i32,
        }

        #[derive(Clone, Debug, PartialEq, Eq)]
        pub struct StaticStructureMetadata {
            pub size: [i32; 3],
            pub jigsaws: &'static [StaticJigsawBlock],
        }

        pub struct StaticStructureMetadataList;

        static STRUCTURE_METADATA_BY_ID: phf::Map<&'static str, usize> = phf::phf_map! {
            #(#by_id_entries)*
        };

        static BLOB: &[u8] = include_bytes!("structure_metadata.bin");

        static METADATA_OFFSETS: [usize; #data_len] = [ #(#offsets),* ];

        /// Each entry is decoded on its first use.
        static METADATA: [OnceLock<StaticStructureMetadata>; #data_len] =
            [const { OnceLock::new() }; #data_len];

        const DIRECTIONS: [BlockDirection; 6] = [
            BlockDirection::Down,
            BlockDirection::Up,
            BlockDirection::North,
            BlockDirection::South,
            BlockDirection::West,
            BlockDirection::East,
        ];

        fn metadata(index: usize) -> &'static StaticStructureMetadata {
            METADATA[index].get_or_init(|| {
                let mut data = Reader(&BLOB[METADATA_OFFSETS[index]..]);
                StaticStructureMetadata {
                    size: data.pos(),
                    jigsaws: data.list(|data| StaticJigsawBlock {
                        pos: data.pos(),
                        name: data.str(),
                        target: data.str(),
                        pool: data.str(),
                        final_state: data.str(),
                        joint: if data.u8() == 1 {
                            StaticJigsawJointType::Aligned
                        } else {
                            StaticJigsawJointType::Rollable
                        },
                        facing: DIRECTIONS[usize::from(data.u8())],
                        up: DIRECTIONS[usize::from(data.u8())],
                        selection_priority: data.i32(),
                        placement_priority: data.i32(),
                    }),
                }
            })
        }

        impl StaticStructureMetadataList {
            #[must_use]
            pub fn get(id: &str) -> Option<&'static StaticStructureMetadata> {
                let key = id.strip_prefix("minecraft:").unwrap_or(id);
                STRUCTURE_METADATA_BY_ID.get(key).map(|&index| metadata(index))
            }

            #[must_use]
            pub const fn all_names() -> &'static [&'static str] {
                &[
                    #(#all_names),*
                ]
            }
        }
    }
}
