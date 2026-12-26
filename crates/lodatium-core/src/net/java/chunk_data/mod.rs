pub mod level_chunk;
pub mod light;
pub mod util;

pub use level_chunk::CChunkData;
pub use light::ChunkLightExt;

use lodatium_world::biome::cached_chunk_resolver::CachedChunkBiomeResolver;
use lodatium_world::chunk::ChunkData;
use lodatium_world::chunk::palette::SectionBiomePalette;
use lodatium_world::level::Level;

#[must_use]
pub fn section_biomes(chunk: &ChunkData, level: &Level) -> Box<[SectionBiomePalette]> {
    CachedChunkBiomeResolver::new(chunk, &level.loaded_chunks, level.biome_zoom_seed())
        .fill_sections()
}
