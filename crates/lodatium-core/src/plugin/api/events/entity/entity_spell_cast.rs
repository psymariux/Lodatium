use lodatium_macros::{Event, cancellable};

/// An event that occurs when a spellcasting entity casts a spell.
///
/// Spells are `summon_vex`, `fangs`, `wololo`, `disappear` and `blindness`. Cancelling
/// drops the spell's effect. Changing `spell` has no effect.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntitySpellCastEvent {
    /// The ID of the spellcaster entity.
    pub entity_id: i32,

    /// The spell name being cast.
    pub spell: String,
}
