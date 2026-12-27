use crate::lodatium::plugin::status_effect;
use crate::state::PluginHostState;
use lodatium_data::effect::StatusEffect;

impl status_effect::Host for PluginHostState {}

macro_rules! status_effects {
    ($($name:ident => $effect:ident,)*) => {
        #[must_use]
        pub const fn from_wasm_status_effect_type(
            effect: status_effect::StatusEffectType,
        ) -> &'static StatusEffect {
            match effect {
                $(status_effect::StatusEffectType::$name => &StatusEffect::$effect,)*
            }
        }

        // The plugin API lacks `breath_of_the_nautilus` and `freezing`.
        fn to_wasm_status_effect_type(
            effect: &StatusEffect,
        ) -> Option<status_effect::StatusEffectType> {
            $(if *effect == StatusEffect::$effect {
                return Some(status_effect::StatusEffectType::$name);
            })*
            None
        }
    };
}

status_effects! {
    Speed => SPEED,
    Slowness => SLOWNESS,
    Haste => HASTE,
    MiningFatigue => MINING_FATIGUE,
    Strength => STRENGTH,
    InstantHealth => INSTANT_HEALTH,
    InstantDamage => INSTANT_DAMAGE,
    JumpBoost => JUMP_BOOST,
    Nausea => NAUSEA,
    Regeneration => REGENERATION,
    Resistance => RESISTANCE,
    FireResistance => FIRE_RESISTANCE,
    WaterBreathing => WATER_BREATHING,
    Invisibility => INVISIBILITY,
    Blindness => BLINDNESS,
    NightVision => NIGHT_VISION,
    Hunger => HUNGER,
    Weakness => WEAKNESS,
    Poison => POISON,
    Wither => WITHER,
    HealthBoost => HEALTH_BOOST,
    Absorption => ABSORPTION,
    Saturation => SATURATION,
    Glowing => GLOWING,
    Levitation => LEVITATION,
    Luck => LUCK,
    Unluck => UNLUCK,
    SlowFalling => SLOW_FALLING,
    ConduitPower => CONDUIT_POWER,
    DolphinsGrace => DOLPHINS_GRACE,
    BadOmen => BAD_OMEN,
    HeroOfTheVillage => HERO_OF_THE_VILLAGE,
    Darkness => DARKNESS,
    TrialOmen => TRIAL_OMEN,
    RaidOmen => RAID_OMEN,
    WindCharged => WIND_CHARGED,
    Weaving => WEAVING,
    Oozing => OOZING,
    Infested => INFESTED,
}

#[must_use]
pub fn to_wasm_status_effect_instance(
    effect: &lodatium_data::potion::Effect,
) -> Option<status_effect::StatusEffectInstance> {
    let wasm_type = to_wasm_status_effect_type(effect.effect_type)?;
    Some(status_effect::StatusEffectInstance {
        effect_type: wasm_type,
        duration: u32::try_from(effect.duration).unwrap_or(0),
        amplifier: effect.amplifier,
        ambient: effect.ambient,
        show_particles: effect.show_particles,
        show_icon: effect.show_icon,
    })
}
