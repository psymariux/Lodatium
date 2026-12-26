/*
 * Prints lodatium_worldgen_math.h results as "name hex-bits" lines over a fixed input set.
 * The lodatium-worldgen-math example `header_parity` prints the same lines from Rust, and
 * .github/scripts/worldgen_header_parity.sh diffs the two for native and wasm32 builds.
 */
#if defined(__clang__) && defined(LODATIUM_TEST_PRE_NO_FMA)
#pragma STDC FP_CONTRACT OFF
#endif

#include "lodatium_worldgen_math.h"

#if defined(__clang__) && !defined(LODATIUM_TEST_PRE_NO_FMA)
#pragma STDC FP_CONTRACT OFF
#endif

#define SAMPLES 2000u

#include "driver.h"

static uint64_t f32_bits(float f) {
    uint32_t u;
    __builtin_memcpy(&u, &f, sizeof(u));
    return u;
}

static double f64_from_bits(uint64_t u) {
    double d;
    __builtin_memcpy(&d, &u, sizeof(d));
    return d;
}

static const double SCALES[5] = {1.0, 300.0, 1e6, 1e10, 1e15};

static double next_value(lodatium_xoroshiro128 *rng, uint32_t *index) {
    static const uint64_t edges[18] = {
        UINT64_C(0x0000000000000000), UINT64_C(0x8000000000000000), UINT64_C(0x3FE0000000000000),
        UINT64_C(0xBFE0000000000000), UINT64_C(0x3FF0000000000000), UINT64_C(0xBFF0000000000000),
        UINT64_C(0x406FF80000000000), UINT64_C(0xC070040000000000), UINT64_C(0x41DFFFFFFFE00000),
        UINT64_C(0xC1E0000000100000), UINT64_C(0x41F0000000040000), UINT64_C(0x7E37E43C8800759C),
        UINT64_C(0xFE37E43C8800759C), UINT64_C(0x0000000000000001), UINT64_C(0x8000000000000001),
        UINT64_C(0x7FF0000000000000), UINT64_C(0xFFF0000000000000), UINT64_C(0x7FF8000000000000)
    };
    uint32_t i = (*index)++;
    if (i < 18u) return f64_from_bits(edges[i]);
    return (lodatium_xoroshiro128_next_f64(rng) * 2.0 - 1.0) * SCALES[i % 5u];
}

static int32_t next_coord(uint64_t s) {
    return (int32_t)((s >> 8) % UINT64_C(2000001)) - 1000000;
}

static void run(void) {
    lodatium_perlin perlin;
    lodatium_perlin_init(&perlin, UINT64_C(0xC0FFEE));
    lodatium_xoroshiro128 rng = lodatium_xoroshiro128_from_seed(UINT64_C(0x5EED));
    uint32_t index = 0;
    len = 0;

    for (uint32_t i = 0; i < SAMPLES; ++i) {
        uint64_t s = lodatium_xoroshiro128_next_u64(&rng);
        int32_t cx = i == 0u ? INT32_MIN : next_coord(s);
        int32_t cy = i == 0u ? INT32_MAX : next_coord(s >> 21);
        int32_t cz = i == 1u ? INT32_MIN : next_coord(s >> 42);
        lodatium_xoroshiro128 child = lodatium_xoroshiro128_from_seed(s);
        line("mix", lodatium_splitmix64_mix(s));
        line("pos2", lodatium_pos_hash_2d(s, cx, cz));
        line("pos3", lodatium_pos_hash_3d(s, cx, cy, cz));
        line("xoro_u64", lodatium_xoroshiro128_next_u64(&child));
        line("xoro_f64", f64_bits(lodatium_xoroshiro128_next_f64(&child)));
        line("unit_f32", f32_bits(lodatium_hash_to_unit_f32(s)));

        double x = next_value(&rng, &index);
        double y = next_value(&rng, &index);
        double z = next_value(&rng, &index);
        double u = lodatium_xoroshiro128_next_f64(&rng);
        line("lerp", f64_bits(lodatium_lerp(x, y, u)));
        line("lerp_any", f64_bits(lodatium_lerp(x, y, z)));
        line("smoothstep", f64_bits(lodatium_smoothstep(x, y, z)));
        line("smootherstep", f64_bits(lodatium_smootherstep(x, y, z)));
        line("remap", f64_bits(lodatium_remap(x, y, z, u, -7.0 * u)));
        line("remap_clamped", f64_bits(lodatium_remap_clamped(x, y, z, u, -7.0 * u)));
        line("bias", f64_bits(lodatium_bias(x, u)));
        line("gain", f64_bits(lodatium_gain(x, u)));
        line("perlin_2d", f64_bits(lodatium_perlin_2d(&perlin, x, z)));
        line("perlin_3d", f64_bits(lodatium_perlin_3d(&perlin, x, y, z)));
        line("fbm", f64_bits(lodatium_fbm_perlin_2d(&perlin, x, z, i % 9u, 1.5 + u, u * 4.0 - 2.0)));
        line("ridged", f64_bits(lodatium_ridged_perlin_2d(&perlin, x, z, i % 7u, 2.0, u * 3.0 - 1.5)));
        line("smooth_union", f64_bits(lodatium_sd_smooth_union(x, y, u * 2.0)));
        lodatium_vec3 p = {x, y, z};
        lodatium_vec3 box = {0.5 + u * 5.0, 1.0 + u * 3.0, 0.25 + u * 4.0};
        line("sd_sphere", f64_bits(lodatium_sd_sphere(p, 1.0 + u * 4.0)));
        line("sd_box", f64_bits(lodatium_sd_box(p, box)));
    }
    /* Targeted edge cases: reflected odd coords, hypot(NaN,0) & ULP sphere, smootherstep, etc. */
    double nan_v = f64_from_bits(UINT64_C(0x7FF8000000000000));
    double inf_v = f64_from_bits(UINT64_C(0x7FF0000000000000));
    lodatium_vec3 p56 = {5.0, 6.0, 0.0};
    lodatium_vec3 pnan = {nan_v, 0.0, 0.0};
    lodatium_vec3 inf_x = {inf_v, 0.0, 0.0};
    lodatium_vec3 zero = {0.0, 0.0, 0.0};
    lodatium_vec3 one = {1.0, 1.0, 1.0};
    lodatium_vec3 radii = {3.0, 1.5, 4.0};
    line("pos2_ref_pos", lodatium_pos_hash_2d(42u, 1, 1));
    line("pos2_ref_neg", lodatium_pos_hash_2d(42u, -1, -1));
    line("pos3_ref_pos", lodatium_pos_hash_3d(42u, 1, 3, 1));
    line("pos3_ref_neg", lodatium_pos_hash_3d(42u, -1, 3, -1));
    line("sd_sphere_56", f64_bits(lodatium_sd_sphere(p56, 7.810249675906655)));
    line("sd_sphere_nan0", f64_bits(lodatium_sd_sphere(pnan, 1.0)));
    line("smooth_union_inf", f64_bits(lodatium_sd_smooth_union(inf_v, inf_v, 1.0)));
    line("smooth_union_k_inf", f64_bits(lodatium_sd_smooth_union(1.0, 2.0, inf_v)));
    line("smooth_union_nan0", f64_bits(lodatium_sd_smooth_union(nan_v, 1.0, 0.0)));
    line("smootherstep_hi", f64_bits(lodatium_smootherstep(0.0, 1.0, 0.9999999999999999)));
    line("smoothstep_eq_nan", f64_bits(lodatium_smoothstep(1.0, 1.0, nan_v)));
    line("remap_eq_nan", f64_bits(lodatium_remap(nan_v, 1.0, 1.0, 0.0, 10.0)));
    line("fbm_zero_1025", f64_bits(lodatium_fbm_perlin_2d(&perlin, 0.0, 0.0, 1025u, 2.0, 0.5)));
    line("sd_ellipsoid_inf", f64_bits(lodatium_sd_ellipsoid(inf_x, one)));
    line("sd_ellipsoid_zero", f64_bits(lodatium_sd_ellipsoid(zero, radii)));
    line("sd_capsule_axis", f64_bits(lodatium_sd_capsule(one, zero, radii, 0.5)));
}
