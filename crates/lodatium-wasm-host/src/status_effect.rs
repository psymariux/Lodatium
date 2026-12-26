use crate::lodatium::plugin::status_effect;
use crate::state::PluginHostState;

impl status_effect::Host for PluginHostState {}

#[must_use]
#[allow(clippy::too_many_lines)]
pub const fn from_wasm_status_effect_type(
    t: status_effect::StatusEffectType,
) -> lodatium_data::status_effect::EffectType {
    match t {
        status_effect::StatusEffectType::Speed => lodatium_data::status_effect::EffectType::Speed,
        status_effect::StatusEffectType::Slowness => {
            lodatium_data::status_effect::EffectType::Slowness
        }
        status_effect::StatusEffectType::Haste => lodatium_data::status_effect::EffectType::Haste,
        status_effect::StatusEffectType::MiningFatigue => {
            lodatium_data::status_effect::EffectType::MiningFatigue
        }
        status_effect::StatusEffectType::Strength => {
            lodatium_data::status_effect::EffectType::Strength
        }
        status_effect::StatusEffectType::InstantHealth => {
            lodatium_data::status_effect::EffectType::InstantHealth
        }
        status_effect::StatusEffectType::InstantDamage => {
            lodatium_data::status_effect::EffectType::InstantDamage
        }
        status_effect::StatusEffectType::JumpBoost => {
            lodatium_data::status_effect::EffectType::JumpBoost
        }
        status_effect::StatusEffectType::Nausea => lodatium_data::status_effect::EffectType::Nausea,
        status_effect::StatusEffectType::Regeneration => {
            lodatium_data::status_effect::EffectType::Regeneration
        }
        status_effect::StatusEffectType::Resistance => {
            lodatium_data::status_effect::EffectType::Resistance
        }
        status_effect::StatusEffectType::FireResistance => {
            lodatium_data::status_effect::EffectType::FireResistance
        }
        status_effect::StatusEffectType::WaterBreathing => {
            lodatium_data::status_effect::EffectType::WaterBreathing
        }
        status_effect::StatusEffectType::Invisibility => {
            lodatium_data::status_effect::EffectType::Invisibility
        }
        status_effect::StatusEffectType::Blindness => {
            lodatium_data::status_effect::EffectType::Blindness
        }
        status_effect::StatusEffectType::NightVision => {
            lodatium_data::status_effect::EffectType::NightVision
        }
        status_effect::StatusEffectType::Hunger => lodatium_data::status_effect::EffectType::Hunger,
        status_effect::StatusEffectType::Weakness => {
            lodatium_data::status_effect::EffectType::Weakness
        }
        status_effect::StatusEffectType::Poison => lodatium_data::status_effect::EffectType::Poison,
        status_effect::StatusEffectType::Wither => lodatium_data::status_effect::EffectType::Wither,
        status_effect::StatusEffectType::HealthBoost => {
            lodatium_data::status_effect::EffectType::HealthBoost
        }
        status_effect::StatusEffectType::Absorption => {
            lodatium_data::status_effect::EffectType::Absorption
        }
        status_effect::StatusEffectType::Saturation => {
            lodatium_data::status_effect::EffectType::Saturation
        }
        status_effect::StatusEffectType::Glowing => {
            lodatium_data::status_effect::EffectType::Glowing
        }
        status_effect::StatusEffectType::Levitation => {
            lodatium_data::status_effect::EffectType::Levitation
        }
        status_effect::StatusEffectType::Luck => lodatium_data::status_effect::EffectType::Luck,
        status_effect::StatusEffectType::Unluck => lodatium_data::status_effect::EffectType::Unluck,
        status_effect::StatusEffectType::SlowFalling => {
            lodatium_data::status_effect::EffectType::SlowFalling
        }
        status_effect::StatusEffectType::ConduitPower => {
            lodatium_data::status_effect::EffectType::ConduitPower
        }
        status_effect::StatusEffectType::DolphinsGrace => {
            lodatium_data::status_effect::EffectType::DolphinsGrace
        }
        status_effect::StatusEffectType::BadOmen => {
            lodatium_data::status_effect::EffectType::BadOmen
        }
        status_effect::StatusEffectType::HeroOfTheVillage => {
            lodatium_data::status_effect::EffectType::HeroOfTheVillage
        }
        status_effect::StatusEffectType::Darkness => {
            lodatium_data::status_effect::EffectType::Darkness
        }
        status_effect::StatusEffectType::TrialOmen => {
            lodatium_data::status_effect::EffectType::TrialOmen
        }
        status_effect::StatusEffectType::RaidOmen => {
            lodatium_data::status_effect::EffectType::RaidOmen
        }
        status_effect::StatusEffectType::WindCharged => {
            lodatium_data::status_effect::EffectType::WindCharged
        }
        status_effect::StatusEffectType::Weaving => {
            lodatium_data::status_effect::EffectType::Weaving
        }
        status_effect::StatusEffectType::Oozing => lodatium_data::status_effect::EffectType::Oozing,
        status_effect::StatusEffectType::Infested => {
            lodatium_data::status_effect::EffectType::Infested
        }
    }
}

#[must_use]
#[allow(clippy::too_many_lines)]
pub const fn to_wasm_status_effect_type(
    t: lodatium_data::status_effect::EffectType,
) -> status_effect::StatusEffectType {
    match t {
        lodatium_data::status_effect::EffectType::Speed => status_effect::StatusEffectType::Speed,
        lodatium_data::status_effect::EffectType::Slowness => {
            status_effect::StatusEffectType::Slowness
        }
        lodatium_data::status_effect::EffectType::Haste => status_effect::StatusEffectType::Haste,
        lodatium_data::status_effect::EffectType::MiningFatigue => {
            status_effect::StatusEffectType::MiningFatigue
        }
        lodatium_data::status_effect::EffectType::Strength => {
            status_effect::StatusEffectType::Strength
        }
        lodatium_data::status_effect::EffectType::InstantHealth => {
            status_effect::StatusEffectType::InstantHealth
        }
        lodatium_data::status_effect::EffectType::InstantDamage => {
            status_effect::StatusEffectType::InstantDamage
        }
        lodatium_data::status_effect::EffectType::JumpBoost => {
            status_effect::StatusEffectType::JumpBoost
        }
        lodatium_data::status_effect::EffectType::Nausea => status_effect::StatusEffectType::Nausea,
        lodatium_data::status_effect::EffectType::Regeneration => {
            status_effect::StatusEffectType::Regeneration
        }
        lodatium_data::status_effect::EffectType::Resistance => {
            status_effect::StatusEffectType::Resistance
        }
        lodatium_data::status_effect::EffectType::FireResistance => {
            status_effect::StatusEffectType::FireResistance
        }
        lodatium_data::status_effect::EffectType::WaterBreathing => {
            status_effect::StatusEffectType::WaterBreathing
        }
        lodatium_data::status_effect::EffectType::Invisibility => {
            status_effect::StatusEffectType::Invisibility
        }
        lodatium_data::status_effect::EffectType::Blindness => {
            status_effect::StatusEffectType::Blindness
        }
        lodatium_data::status_effect::EffectType::NightVision => {
            status_effect::StatusEffectType::NightVision
        }
        lodatium_data::status_effect::EffectType::Hunger => status_effect::StatusEffectType::Hunger,
        lodatium_data::status_effect::EffectType::Weakness => {
            status_effect::StatusEffectType::Weakness
        }
        lodatium_data::status_effect::EffectType::Poison => status_effect::StatusEffectType::Poison,
        lodatium_data::status_effect::EffectType::Wither => status_effect::StatusEffectType::Wither,
        lodatium_data::status_effect::EffectType::HealthBoost => {
            status_effect::StatusEffectType::HealthBoost
        }
        lodatium_data::status_effect::EffectType::Absorption => {
            status_effect::StatusEffectType::Absorption
        }
        lodatium_data::status_effect::EffectType::Saturation => {
            status_effect::StatusEffectType::Saturation
        }
        lodatium_data::status_effect::EffectType::Glowing => {
            status_effect::StatusEffectType::Glowing
        }
        lodatium_data::status_effect::EffectType::Levitation => {
            status_effect::StatusEffectType::Levitation
        }
        lodatium_data::status_effect::EffectType::Luck => status_effect::StatusEffectType::Luck,
        lodatium_data::status_effect::EffectType::Unluck => status_effect::StatusEffectType::Unluck,
        lodatium_data::status_effect::EffectType::SlowFalling => {
            status_effect::StatusEffectType::SlowFalling
        }
        lodatium_data::status_effect::EffectType::ConduitPower => {
            status_effect::StatusEffectType::ConduitPower
        }
        lodatium_data::status_effect::EffectType::DolphinsGrace => {
            status_effect::StatusEffectType::DolphinsGrace
        }
        lodatium_data::status_effect::EffectType::BadOmen => {
            status_effect::StatusEffectType::BadOmen
        }
        lodatium_data::status_effect::EffectType::HeroOfTheVillage => {
            status_effect::StatusEffectType::HeroOfTheVillage
        }
        lodatium_data::status_effect::EffectType::Darkness => {
            status_effect::StatusEffectType::Darkness
        }
        lodatium_data::status_effect::EffectType::TrialOmen => {
            status_effect::StatusEffectType::TrialOmen
        }
        lodatium_data::status_effect::EffectType::RaidOmen => {
            status_effect::StatusEffectType::RaidOmen
        }
        lodatium_data::status_effect::EffectType::WindCharged => {
            status_effect::StatusEffectType::WindCharged
        }
        lodatium_data::status_effect::EffectType::Weaving => {
            status_effect::StatusEffectType::Weaving
        }
        lodatium_data::status_effect::EffectType::Oozing => status_effect::StatusEffectType::Oozing,
        lodatium_data::status_effect::EffectType::Infested => {
            status_effect::StatusEffectType::Infested
        }
    }
}

#[must_use]
pub fn to_wasm_status_effect_instance(
    effect: &lodatium_data::potion::Effect,
) -> Option<status_effect::StatusEffectInstance> {
    let name = effect
        .effect_type
        .minecraft_name
        .strip_prefix("minecraft:")
        .unwrap_or(effect.effect_type.minecraft_name);
    let effect_type_enum = lodatium_data::status_effect::EffectType::from_name(name)?;
    let wasm_type = to_wasm_status_effect_type(effect_type_enum);
    Some(status_effect::StatusEffectInstance {
        effect_type: wasm_type,
        duration: u32::try_from(effect.duration).unwrap_or(0),
        amplifier: effect.amplifier,
        ambient: effect.ambient,
        show_particles: effect.show_particles,
        show_icon: effect.show_icon,
    })
}
