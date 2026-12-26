/*
 * Lodatium worldgen worker ABI (core wasm32, imports from module "lodatium").
 *
 * x/z are 0..15 in the center chunk, dx/dz are -16..31 from its origin, y is world Y.
 * A pointer range outside linear memory traps. Functions taking (out, cap) return the full
 * length and write at most cap elements. Error statuses are negative and -(status + 1) bytes
 * of the message were written to err.
 */
#ifndef LODATIUM_WORLDGEN_H
#define LODATIUM_WORLDGEN_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#if defined(__wasm__)
#define LODATIUM_IMPORT(name) __attribute__((import_module("lodatium"), import_name(#name)))
#define LODATIUM_EXPORT(name) __attribute__((export_name(#name)))
#else
#define LODATIUM_IMPORT(name)
#define LODATIUM_EXPORT(name)
#endif

typedef uint16_t lodatium_block_state_t;

typedef enum {
    LODATIUM_PHASE_BIOMES = 0,
    LODATIUM_PHASE_NOISE = 1,
    LODATIUM_PHASE_SURFACE = 2,
    LODATIUM_PHASE_CARVERS = 3,
    LODATIUM_PHASE_FEATURES = 4,
} lodatium_phase;

typedef enum {
    LODATIUM_HEIGHTMAP_WORLD_SURFACE = 0,
    LODATIUM_HEIGHTMAP_OCEAN_FLOOR = 1,
    LODATIUM_HEIGHTMAP_MOTION_BLOCKING = 2,
    LODATIUM_HEIGHTMAP_MOTION_BLOCKING_NO_LEAVES = 3,
} lodatium_heightmap_kind;

typedef enum {
    LODATIUM_ROTATION_NONE = 0,
    LODATIUM_ROTATION_CLOCKWISE_90 = 1,
    LODATIUM_ROTATION_CLOCKWISE_180 = 2,
    LODATIUM_ROTATION_COUNTERCLOCKWISE_90 = 3,
} lodatium_rotation;

typedef enum {
    LODATIUM_MIRROR_NONE = 0,
    LODATIUM_MIRROR_LEFT_RIGHT = 1,
    LODATIUM_MIRROR_FRONT_BACK = 2,
} lodatium_mirror;

typedef enum {
    LODATIUM_LOG_TRACE = 0,
    LODATIUM_LOG_DEBUG = 1,
    LODATIUM_LOG_INFO = 2,
    LODATIUM_LOG_WARN = 3,
    LODATIUM_LOG_ERROR = 4,
} lodatium_log_level;

typedef struct {
    uint8_t x;
    uint8_t z;
    lodatium_block_state_t state_id;
    int32_t y;
} lodatium_block_entry;

typedef struct {
    int8_t dx;
    int8_t dz;
    lodatium_block_state_t state_id;
    int32_t y;
} lodatium_neighbor_block_entry;

typedef struct {
    int32_t x;
    int32_t y;
    int32_t z;
} lodatium_spawn_position;

/* 256 values indexed x * 16 + z. */
typedef struct {
    int32_t y[256];
} lodatium_heightmap;

/* 4096 states ordered local_y * 256 + z * 16 + x. */
typedef struct {
    lodatium_block_state_t states[4096];
} lodatium_section_blocks;

/* Exports. Only memory and wg_generate_phase are required. wg_alloc is only needed when the
 * worker receives non-empty config bytes.
 * A trap disables the worker until restart; running out of fuel only fails that phase of that
 * chunk. Phases with a vanilla generator fall back to it; the others are skipped and the chunks
 * are saved without them. */

LODATIUM_EXPORT(wg_alloc) void *wg_alloc(size_t size, size_t align);
/* config comes from wg_alloc(len, 1), or is null when len is 0. The guest owns it. */
LODATIUM_EXPORT(wg_init) void wg_init(int64_t seed, uint8_t *config, size_t len);
LODATIUM_EXPORT(wg_generate_phase) void wg_generate_phase(lodatium_phase phase);
/* Return a pointer to a static lodatium_spawn_position (read immediately by the host),
 * or NULL for the default spawn. */
LODATIUM_EXPORT(wg_find_spawn_position)
const lodatium_spawn_position *wg_find_spawn_position(void);
/* INT64_MIN keeps vanilla's estimate. */
LODATIUM_EXPORT(wg_structure_surface) int64_t wg_structure_surface(int32_t x, int32_t z);
/* -1 keeps the vanilla biome source. */
LODATIUM_EXPORT(wg_structure_biome) int32_t wg_structure_biome(int32_t x, int32_t y, int32_t z);

/* Imports. Block state lookups return -1 when not found. */

LODATIUM_IMPORT(log) void lodatium_log(lodatium_log_level level, const char *msg, size_t len);

LODATIUM_IMPORT(get_default_block_state)
int32_t lodatium_get_default_block_state(const char *name, size_t name_len);
/* props is "key=value,key=value". */
LODATIUM_IMPORT(resolve_block_state)
int32_t lodatium_resolve_block_state(const char *name, size_t name_len, const char *props,
                                    size_t props_len);
LODATIUM_IMPORT(is_block_in_tag)
bool lodatium_is_block_in_tag(lodatium_block_state_t state_id, const char *tag, size_t tag_len);
LODATIUM_IMPORT(rotate_block_state)
int32_t lodatium_rotate_block_state(lodatium_block_state_t state_id, lodatium_rotation rotation);
LODATIUM_IMPORT(mirror_block_state)
int32_t lodatium_mirror_block_state(lodatium_block_state_t state_id, lodatium_mirror mirror);

LODATIUM_IMPORT(get_x) int32_t lodatium_get_x(void);
LODATIUM_IMPORT(get_z) int32_t lodatium_get_z(void);
LODATIUM_IMPORT(get_min_y) int32_t lodatium_get_min_y(void);
LODATIUM_IMPORT(get_height) uint32_t lodatium_get_height(void);
LODATIUM_IMPORT(get_sea_level) int32_t lodatium_get_sea_level(void);
LODATIUM_IMPORT(get_dimension) size_t lodatium_get_dimension(char *out, size_t cap);

/* Runs at most once per phase. */
LODATIUM_IMPORT(run_vanilla) bool lodatium_run_vanilla(void);
LODATIUM_IMPORT(sample_vanilla_biome_id)
int32_t lodatium_sample_vanilla_biome_id(int32_t x, int32_t y, int32_t z);
/* INT64_MIN without a vanilla generator. */
LODATIUM_IMPORT(sample_vanilla_height) int64_t lodatium_sample_vanilla_height(int32_t x, int32_t z);

LODATIUM_IMPORT(get_block_state_id)
lodatium_block_state_t lodatium_get_block_state_id(uint8_t x, int32_t y, uint8_t z);
LODATIUM_IMPORT(set_block_state_id)
void lodatium_set_block_state_id(uint8_t x, int32_t y, uint8_t z, lodatium_block_state_t state_id);
LODATIUM_IMPORT(is_air) bool lodatium_is_air(uint8_t x, int32_t y, uint8_t z);
LODATIUM_IMPORT(is_solid) bool lodatium_is_solid(uint8_t x, int32_t y, uint8_t z);
LODATIUM_IMPORT(is_liquid) bool lodatium_is_liquid(uint8_t x, int32_t y, uint8_t z);
LODATIUM_IMPORT(replace_block)
bool lodatium_replace_block(uint8_t x, int32_t y, uint8_t z, lodatium_block_state_t expected,
                           lodatium_block_state_t new_state);
LODATIUM_IMPORT(get_top_y) int32_t lodatium_get_top_y(uint8_t x, uint8_t z);
LODATIUM_IMPORT(get_top_y_by_kind)
int32_t lodatium_get_top_y_by_kind(uint8_t x, uint8_t z, lodatium_heightmap_kind kind);
LODATIUM_IMPORT(fill_layer) void lodatium_fill_layer(int32_t y, lodatium_block_state_t state_id);
LODATIUM_IMPORT(fill_cuboid)
void lodatium_fill_cuboid(uint8_t min_x, int32_t min_y, uint8_t min_z, uint8_t max_x, int32_t max_y,
                         uint8_t max_z, lodatium_block_state_t state_id);

LODATIUM_IMPORT(get_heightmap_by_kind)
size_t lodatium_get_heightmap_by_kind(lodatium_heightmap_kind kind, lodatium_heightmap *out);
/* Ranges taller than the chunk return 0. */
LODATIUM_IMPORT(get_column_blocks)
size_t lodatium_get_column_blocks(uint8_t x, uint8_t z, int32_t min_y, int32_t max_y,
                                 lodatium_block_state_t *out, size_t cap);
LODATIUM_IMPORT(set_column_blocks)
void lodatium_set_column_blocks(uint8_t x, uint8_t z, int32_t min_y,
                               const lodatium_block_state_t *states, size_t count);
LODATIUM_IMPORT(set_blocks_batch)
void lodatium_set_blocks_batch(const lodatium_block_entry *entries, size_t count);
LODATIUM_IMPORT(get_section_blocks)
size_t lodatium_get_section_blocks(int32_t section_y, lodatium_section_blocks *out);
LODATIUM_IMPORT(set_section_blocks)
void lodatium_set_section_blocks(int32_t section_y, const lodatium_block_state_t *states,
                                size_t count);

LODATIUM_IMPORT(get_biome_id) uint8_t lodatium_get_biome_id(uint8_t x, int32_t y, uint8_t z);
LODATIUM_IMPORT(set_biome_id)
void lodatium_set_biome_id(uint8_t x, int32_t y, uint8_t z, uint8_t biome_id);
LODATIUM_IMPORT(fill_biome_id) void lodatium_fill_biome_id(uint8_t biome_id);
LODATIUM_IMPORT(get_biomes_grid) size_t lodatium_get_biomes_grid(uint8_t *out, size_t cap);
LODATIUM_IMPORT(set_biomes_grid) void lodatium_set_biomes_grid(const uint8_t *biomes, size_t len);

LODATIUM_IMPORT(set_block_entity_nbt)
int32_t lodatium_set_block_entity_nbt(uint8_t x, int32_t y, uint8_t z, const uint8_t *nbt,
                                     size_t nbt_len, char *err, size_t err_cap);
/* Pass (NULL, 0) for no NBT. */
LODATIUM_IMPORT(spawn_initial_entity)
int32_t lodatium_spawn_initial_entity(const char *entity_type, size_t entity_type_len, double x,
                                     double y, double z, const uint8_t *nbt, size_t nbt_len,
                                     char *err, size_t err_cap);
/* Returns the number of blocks placed. */
LODATIUM_IMPORT(place_structure_nbt)
int32_t lodatium_place_structure_nbt(int32_t dx, int32_t y, int32_t dz, const uint8_t *nbt,
                                    size_t nbt_len, lodatium_rotation rotation,
                                    lodatium_mirror mirror, char *err, size_t err_cap);

/* Neighbor access exists only during LODATIUM_PHASE_FEATURES. */
LODATIUM_IMPORT(has_neighbor_access) bool lodatium_has_neighbor_access(void);
LODATIUM_IMPORT(get_neighbor_block)
lodatium_block_state_t lodatium_get_neighbor_block(int8_t dx, int32_t y, int8_t dz);
LODATIUM_IMPORT(set_neighbor_block)
void lodatium_set_neighbor_block(int8_t dx, int32_t y, int8_t dz, lodatium_block_state_t state_id);
LODATIUM_IMPORT(set_neighbor_blocks_batch)
void lodatium_set_neighbor_blocks_batch(const lodatium_neighbor_block_entry *entries,
                                       size_t count);

#undef LODATIUM_IMPORT
#undef LODATIUM_EXPORT

#ifdef __cplusplus
}
#endif

#endif
