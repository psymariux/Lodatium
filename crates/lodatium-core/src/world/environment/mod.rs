use lodatium_data::biome::{SpawnCosts, Spawner};
use lodatium_data::dimension::BedRule;
use lodatium_data::entity::{EntityType, MobCategory};
use lodatium_data::environment_attribute::{
    Activity, DayTimeline, EarlyGameTimeline, EnvironmentAttribute, MoonPhase, MoonTimeline,
    VillagerScheduleTimeline, sample_activity_track, sample_bool_track, sample_float_track,
    sample_moon_phase_track, sample_step_float_track, sample_unbounded_bool_track,
};
use lodatium_util::math::{lerp, position::BlockPos};
use lodatium_world::generation::datapack_worldgen::{has_datapack_worldgen, natural_spawn_cost};

use std::sync::Arc;

use super::World;

pub mod brightness;
pub mod datapack;
mod light;
mod queries;
pub mod sleep_status;
pub mod time;
pub mod weather;

/// Environment attribute accessor for a world, matching vanilla's `EnvironmentAttributeSystem`.
pub struct EnvironmentAttributes<'a> {
    world: &'a World,
}

impl<'a> EnvironmentAttributes<'a> {
    #[must_use]
    pub const fn new(world: &'a World) -> Self {
        Self { world }
    }

    fn datapack_registry(&self) -> Option<Arc<datapack::EnvironmentRegistry>> {
        let reg = self
            .world
            .server
            .upgrade()?
            .datapack_manager
            .environment_registry();
        (!reg.is_empty()).then_some(reg)
    }

    fn base_dimension_value_f32(&self, attribute: EnvironmentAttribute) -> f32 {
        match attribute {
            EnvironmentAttribute::GameplaySkyLightLevel => {
                let base = self.world.dimension.effective_sky_light_level();
                let multiplier =
                    if self.world.dimension.has_skylight && !self.world.dimension.has_fixed_time {
                        sample_float_track(
                            DayTimeline::SKY_LIGHT_LEVEL_KEYFRAMES,
                            DayTimeline::PERIOD_TICKS,
                            self.world.get_time_of_day(),
                        )
                    } else {
                        1.0
                    };
                base * multiplier
            }
            EnvironmentAttribute::GameplaySurfaceSlimeSpawnChance => {
                if self.world.dimension.has_skylight && !self.world.dimension.has_fixed_time {
                    sample_step_float_track(
                        MoonTimeline::SURFACE_SLIME_SPAWN_CHANCE_KEYFRAMES,
                        MoonTimeline::PERIOD_TICKS,
                        self.world.get_time_of_day(),
                    )
                } else {
                    0.0
                }
            }
            EnvironmentAttribute::GameplayCatWakingUpGiftChance => {
                if self.world.dimension.has_skylight && !self.world.dimension.has_fixed_time {
                    sample_step_float_track(
                        DayTimeline::CAT_WAKING_UP_GIFT_CHANCE_KEYFRAMES,
                        DayTimeline::PERIOD_TICKS,
                        self.world.get_time_of_day(),
                    )
                } else {
                    0.0
                }
            }
            EnvironmentAttribute::VisualSunAngle => {
                super::calculate_celestial_angle(self.world.get_time_of_day()) * 360.0
            }
            EnvironmentAttribute::VisualMoonAngle => {
                (super::calculate_celestial_angle(self.world.get_time_of_day()) * 360.0 + 180.0)
                    .rem_euclid(360.0)
            }
            EnvironmentAttribute::GameplayCreatureWorldGenSpawnProbability => 0.1,
            _ => 0.0,
        }
    }

    fn raw_dimension_value_f32(&self, attribute: EnvironmentAttribute) -> f32 {
        match attribute {
            EnvironmentAttribute::GameplaySkyLightLevel => {
                self.world.dimension.effective_sky_light_level()
            }
            EnvironmentAttribute::VisualSunAngle => {
                super::calculate_celestial_angle(self.world.get_time_of_day()) * 360.0
            }
            EnvironmentAttribute::VisualMoonAngle => {
                (super::calculate_celestial_angle(self.world.get_time_of_day()) * 360.0 + 180.0)
                    .rem_euclid(360.0)
            }
            EnvironmentAttribute::GameplayCreatureWorldGenSpawnProbability => 0.1,
            _ => 0.0,
        }
    }

    /// Evaluates a float environment attribute at the dimension level (e.g. `EnvironmentAttributes.SKY_LIGHT_LEVEL`).
    #[must_use]
    pub fn get_dimension_value_f32(&self, attribute: EnvironmentAttribute) -> f32 {
        let reg = self.datapack_registry();
        let dim_id = self.world.dimension.minecraft_name;
        let has_custom_track = !self.world.dimension.has_fixed_time
            && reg.as_ref().is_some_and(|r| {
                r.has_timeline_track(dim_id, self.world.dimension.timelines, attribute)
            });
        let mut level = if has_custom_track {
            self.raw_dimension_value_f32(attribute)
        } else {
            self.base_dimension_value_f32(attribute)
        };
        if let Some(reg) = reg {
            if let Some(dim_ov) = reg.dimension_overrides.get(dim_id) {
                level = dim_ov.attributes.apply_f32(attribute, level);
            }
            if has_custom_track
                && let Some(tl) = reg.apply_timeline_f32(
                    dim_id,
                    self.world.dimension.timelines,
                    attribute,
                    self.world.get_time_of_day(),
                    level,
                )
            {
                level = tl;
            }
        }
        if attribute == EnvironmentAttribute::GameplaySkyLightLevel {
            if self.world.dimension.has_skylight {
                let (rain_level, thunder_level) = {
                    let weather = self
                        .world
                        .weather
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    (weather.rain_level, weather.thunder_level)
                };
                level = Self::apply_weather_sky_light(level, rain_level, thunder_level);
            }
            return level.clamp(0.0, 15.0);
        }
        level
    }

    fn apply_weather_sky_light(mut level: f32, rain_level: f32, thunder_level: f32) -> f32 {
        // Level.getThunderLevel scales thunder by rain before WeatherAttributes.addLayer.
        let thunder_level = thunder_level * rain_level;
        let rain_adj = rain_level - thunder_level;
        if rain_adj > 0.0 {
            let rain_target = 4.0;
            let rain_value = lerp(0.3125, level, rain_target);
            level = lerp(rain_adj, level, rain_value);
        }
        if thunder_level > 0.0 {
            let thunder_target = 4.0;
            let thunder_value = lerp(0.52734375, level, thunder_target);
            level = lerp(thunder_level, level, thunder_value);
        }
        level
    }

    fn base_dimension_value_bool(&self, attribute: EnvironmentAttribute) -> bool {
        match attribute {
            EnvironmentAttribute::GameplayFastLava => self.world.dimension.fast_lava,
            EnvironmentAttribute::GameplayWaterEvaporates => self.world.dimension.water_evaporates,
            EnvironmentAttribute::GameplayRespawnAnchorWorks => {
                self.world.dimension.respawn_anchor_works
            }
            EnvironmentAttribute::GameplayPiglinsZombify => self.world.dimension.piglins_zombify,
            EnvironmentAttribute::GameplaySnowGolemMelts => self.world.dimension.snow_golem_melts,
            EnvironmentAttribute::GameplayCanStartRaid => self.world.dimension.can_start_raid,
            EnvironmentAttribute::GameplayNetherPortalSpawnsPiglin => {
                self.world.dimension.nether_portal_spawns_piglin
            }
            EnvironmentAttribute::GameplayCanPillagerPatrolSpawn => {
                self.world.dimension.has_skylight
                    && !self.world.dimension.has_fixed_time
                    && sample_unbounded_bool_track(
                        EarlyGameTimeline::CAN_PILLAGER_PATROL_SPAWN_KEYFRAMES,
                        self.world.get_time_of_day(),
                    )
            }
            EnvironmentAttribute::GameplayMonstersBurn => {
                self.world.dimension.has_skylight
                    && !self.world.dimension.has_fixed_time
                    && sample_bool_track(
                        DayTimeline::MONSTERS_BURN_KEYFRAMES,
                        DayTimeline::PERIOD_TICKS,
                        self.world.get_time_of_day(),
                    )
            }
            EnvironmentAttribute::GameplayBeesStayInHive => {
                let raining = {
                    let weather = self
                        .world
                        .weather
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    weather.raining
                };
                raining
                    || !self.world.dimension.has_skylight
                    || sample_bool_track(
                        DayTimeline::BEES_STAY_IN_HIVE_KEYFRAMES,
                        DayTimeline::PERIOD_TICKS,
                        self.world.get_time_of_day(),
                    )
            }
            EnvironmentAttribute::GameplayCreakingActive => {
                self.world.dimension.has_skylight
                    && !self.world.dimension.has_fixed_time
                    && sample_bool_track(
                        DayTimeline::CREAKING_ACTIVE_KEYFRAMES,
                        DayTimeline::PERIOD_TICKS,
                        self.world.get_time_of_day(),
                    )
            }
            _ => false,
        }
    }

    const fn raw_dimension_value_bool(&self, attribute: EnvironmentAttribute) -> bool {
        match attribute {
            EnvironmentAttribute::GameplayFastLava => self.world.dimension.fast_lava,
            EnvironmentAttribute::GameplayWaterEvaporates => self.world.dimension.water_evaporates,
            EnvironmentAttribute::GameplayRespawnAnchorWorks => {
                self.world.dimension.respawn_anchor_works
            }
            EnvironmentAttribute::GameplayPiglinsZombify => self.world.dimension.piglins_zombify,
            EnvironmentAttribute::GameplaySnowGolemMelts => self.world.dimension.snow_golem_melts,
            EnvironmentAttribute::GameplayCanStartRaid => self.world.dimension.can_start_raid,
            EnvironmentAttribute::GameplayNetherPortalSpawnsPiglin => {
                self.world.dimension.nether_portal_spawns_piglin
            }
            EnvironmentAttribute::GameplayBeesStayInHive => !self.world.dimension.has_skylight,
            _ => false,
        }
    }

    /// Evaluates a boolean environment attribute at the dimension level.
    #[must_use]
    pub fn get_dimension_value_bool(&self, attribute: EnvironmentAttribute) -> bool {
        let reg = self.datapack_registry();
        let dim_id = self.world.dimension.minecraft_name;
        let has_custom_track = !self.world.dimension.has_fixed_time
            && reg.as_ref().is_some_and(|r| {
                r.has_timeline_track(dim_id, self.world.dimension.timelines, attribute)
            });
        let mut value = if has_custom_track {
            self.raw_dimension_value_bool(attribute)
        } else {
            self.base_dimension_value_bool(attribute)
        };
        if let Some(reg) = reg {
            if let Some(dim_ov) = reg.dimension_overrides.get(dim_id) {
                value = dim_ov.attributes.apply_bool(attribute, value);
            }
            if has_custom_track
                && let Some(tl) = reg.apply_timeline_bool(
                    dim_id,
                    self.world.dimension.timelines,
                    attribute,
                    self.world.get_time_of_day(),
                    value,
                )
            {
                value = tl;
            }
        }
        if attribute == EnvironmentAttribute::GameplayBeesStayInHive && !value {
            return self
                .world
                .weather
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .raining;
        }
        value
    }

    /// Evaluates a `BedRule` environment attribute at the dimension level.
    #[must_use]
    pub fn get_dimension_value_bed_rule(&self) -> BedRule {
        if let Some(reg) = self.datapack_registry()
            && let Some(rule) = reg
                .dimension_overrides
                .get(self.world.dimension.minecraft_name)
                .and_then(|o| o.attributes.bed_rule)
        {
            return rule;
        }
        self.world.dimension.bed_rule
    }

    /// Evaluates a `TriState` environment attribute at the dimension level.
    #[must_use]
    pub fn get_dimension_value_tri_state(&self, attribute: EnvironmentAttribute) -> Option<bool> {
        let mut value = match attribute {
            EnvironmentAttribute::GameplayEyeblossomOpen => (self.world.dimension.has_skylight
                && !self.world.dimension.has_fixed_time)
                .then(|| {
                    sample_bool_track(
                        DayTimeline::EYEBLOSSOM_OPEN_KEYFRAMES,
                        DayTimeline::PERIOD_TICKS,
                        self.world.get_time_of_day(),
                    )
                }),
            _ => None,
        };
        if let Some(reg) = self.datapack_registry() {
            let dim_id = self.world.dimension.minecraft_name;
            if let Some(dim_ov) = reg.dimension_overrides.get(dim_id) {
                value = dim_ov.attributes.apply_tri_state(attribute, value);
            }
            if !self.world.dimension.has_fixed_time
                && let Some(tl) = reg.apply_timeline_tri_state(
                    dim_id,
                    self.world.dimension.timelines,
                    attribute,
                    self.world.get_time_of_day(),
                )
            {
                value = tl;
            }
        }
        value
    }

    /// Evaluates the current `MoonPhase` from the moon timeline.
    #[must_use]
    pub fn get_dimension_value_moon_phase(&self) -> MoonPhase {
        let mut phase = sample_moon_phase_track(
            MoonTimeline::MOON_PHASE_KEYFRAMES,
            MoonTimeline::PERIOD_TICKS,
            self.world.get_time_of_day(),
        );
        if let Some(reg) = self.datapack_registry() {
            let dim_id = self.world.dimension.minecraft_name;
            if let Some(ov) = reg
                .dimension_overrides
                .get(dim_id)
                .and_then(|o| o.attributes.moon_phase)
            {
                phase = ov;
            }
            if !self.world.dimension.has_fixed_time
                && let Some(tl) = reg.apply_timeline_moon_phase(
                    dim_id,
                    self.world.dimension.timelines,
                    self.world.get_time_of_day(),
                )
            {
                phase = tl;
            }
        }
        phase
    }

    /// Evaluates the current villager `Activity` from the villager schedule timeline.
    #[must_use]
    pub fn get_dimension_value_activity(&self, baby: bool) -> Activity {
        let mut activity = if baby {
            sample_activity_track(
                VillagerScheduleTimeline::BABY_VILLAGER_ACTIVITY_KEYFRAMES,
                VillagerScheduleTimeline::PERIOD_TICKS,
                self.world.get_time_of_day(),
            )
        } else {
            sample_activity_track(
                VillagerScheduleTimeline::VILLAGER_ACTIVITY_KEYFRAMES,
                VillagerScheduleTimeline::PERIOD_TICKS,
                self.world.get_time_of_day(),
            )
        };
        if let Some(reg) = self.datapack_registry() {
            let dim_id = self.world.dimension.minecraft_name;
            if let Some(ov) = reg.dimension_overrides.get(dim_id).and_then(|o| {
                if baby {
                    o.attributes.baby_villager_activity
                } else {
                    o.attributes.villager_activity
                }
            }) {
                activity = ov;
            }
            if !self.world.dimension.has_fixed_time
                && let Some(tl) = reg.apply_timeline_activity(
                    dim_id,
                    self.world.dimension.timelines,
                    baby,
                    self.world.get_time_of_day(),
                )
            {
                activity = tl;
            }
        }
        activity
    }

    /// Evaluates a boolean environment attribute at a position.
    #[must_use]
    pub fn get_value_bool(&self, attribute: EnvironmentAttribute, pos: &BlockPos) -> bool {
        let biome = self.world.get_biome(pos);
        let base = biome
            .boolean_attributes
            .iter()
            .find_map(|(key, value)| (*key == attribute).then_some(*value))
            .unwrap_or_else(|| self.get_dimension_value_bool(attribute));
        self.datapack_registry()
            .and_then(|reg| {
                reg.biome_overrides
                    .get(biome.registry_id)
                    .map(|ov| ov.apply_bool(attribute, base))
            })
            .unwrap_or(base)
    }

    /// Evaluates a float environment attribute at a position.
    #[must_use]
    pub fn get_value_f32(&self, attribute: EnvironmentAttribute, pos: &BlockPos) -> f32 {
        let biome = self.world.get_biome(pos);
        let base = match attribute {
            EnvironmentAttribute::GameplayCreatureWorldGenSpawnProbability => {
                biome.creature_spawn_probability
            }
            _ => self.get_dimension_value_f32(attribute),
        };
        self.datapack_registry()
            .and_then(|reg| {
                reg.biome_overrides
                    .get(biome.registry_id)
                    .map(|ov| ov.apply_f32(attribute, base))
            })
            .unwrap_or(base)
    }

    /// Evaluates `EnvironmentAttributes.NATURAL_MOB_SPAWNS` spawner entries for `category` at `pos`.
    #[must_use]
    pub fn get_natural_mob_spawners(
        &self,
        category: &'static MobCategory,
        pos: &BlockPos,
    ) -> &'static [Spawner] {
        let spawners = &self.world.get_biome(pos).spawners;
        match category.id {
            id if id == MobCategory::MONSTER.id => spawners.monster,
            id if id == MobCategory::CREATURE.id => spawners.creature,
            id if id == MobCategory::AMBIENT.id => spawners.ambient,
            id if id == MobCategory::AXOLOTLS.id => spawners.axolotls,
            id if id == MobCategory::UNDERGROUND_WATER_CREATURE.id => {
                spawners.underground_water_creature
            }
            id if id == MobCategory::WATER_CREATURE.id => spawners.water_creature,
            id if id == MobCategory::WATER_AMBIENT.id => spawners.water_ambient,
            _ => spawners.misc,
        }
    }

    /// Evaluates `EnvironmentAttributes.NATURAL_MOB_SPAWNS` spawn cost for `entity_type` at `pos`.
    #[must_use]
    pub fn get_natural_mob_spawn_cost(
        &self,
        entity_type: &'static EntityType,
        pos: &BlockPos,
    ) -> Option<&'static SpawnCosts> {
        if !SpawnCosts::applies_to(entity_type) && !has_datapack_worldgen() {
            return None;
        }
        natural_spawn_cost(self.world.get_biome(pos), entity_type.resource_name)
    }

    /// Evaluates a `BedRule` environment attribute at a position.
    #[must_use]
    pub fn get_value_bed_rule(&self, pos: &BlockPos) -> BedRule {
        if let Some(reg) = self.datapack_registry()
            && let Some(rule) = reg
                .biome_overrides
                .get(self.world.get_biome(pos).registry_id)
                .and_then(|ov| ov.bed_rule)
        {
            return rule;
        }
        self.get_dimension_value_bed_rule()
    }

    /// Evaluates a `TriState` environment attribute at a position.
    #[must_use]
    pub fn get_value_tri_state(
        &self,
        attribute: EnvironmentAttribute,
        pos: &BlockPos,
    ) -> Option<bool> {
        let base = self.get_dimension_value_tri_state(attribute);
        self.datapack_registry()
            .and_then(|reg| {
                reg.biome_overrides
                    .get(self.world.get_biome(pos).registry_id)
                    .map(|ov| ov.apply_tri_state(attribute, base))
            })
            .unwrap_or(base)
    }

    /// Evaluates the current `MoonPhase` at a position.
    #[must_use]
    pub fn get_value_moon_phase(&self, pos: &BlockPos) -> MoonPhase {
        if let Some(reg) = self.datapack_registry()
            && let Some(phase) = reg
                .biome_overrides
                .get(self.world.get_biome(pos).registry_id)
                .and_then(|ov| ov.moon_phase)
        {
            return phase;
        }
        self.get_dimension_value_moon_phase()
    }

    /// Evaluates the current villager `Activity` at a position.
    #[must_use]
    pub fn get_value_activity(&self, baby: bool, pos: &BlockPos) -> Activity {
        if let Some(reg) = self.datapack_registry()
            && let Some(act) = reg
                .biome_overrides
                .get(self.world.get_biome(pos).registry_id)
                .and_then(|ov| {
                    if baby {
                        ov.baby_villager_activity
                    } else {
                        ov.villager_activity
                    }
                })
        {
            return act;
        }
        self.get_dimension_value_activity(baby)
    }
}

#[cfg(test)]
mod tests {
    use super::EnvironmentAttributes;

    #[test]
    fn daylight_detector_sky_light_matches_vanilla_steady_weather() {
        // Captured from vanilla 26.3 EnvironmentAttributeSystem with WeatherAttributes layers.
        for (base, rain, thunder, expected) in [
            (15.0, 0.0, 0.0, 15.0f32),
            (15.0, 1.0, 0.0, 11.5625),
            (15.0, 1.0, 1.0, 9.199_219),
            (4.0, 1.0, 1.0, 4.0),
        ] {
            assert_eq!(
                EnvironmentAttributes::apply_weather_sky_light(base, rain, thunder).to_bits(),
                expected.to_bits(),
                "base={base}, rain={rain}, thunder={thunder}",
            );
        }
    }

    #[test]
    fn daylight_detector_sky_light_matches_vanilla_thunder_transitions() {
        // WeatherAccess uses Level.getThunderLevel(1), which scales raw thunder by rain.
        for (rain, thunder, expected) in [
            (0.2, 0.2, 14.229_57f32),
            (0.5, 0.5, 12.803_726),
            (0.0, 1.0, 15.0),
            (0.2, 1.0, 13.839_844),
        ] {
            assert_eq!(
                EnvironmentAttributes::apply_weather_sky_light(15.0, rain, thunder).to_bits(),
                expected.to_bits(),
                "rain={rain}, thunder={thunder}",
            );
        }
    }
}
