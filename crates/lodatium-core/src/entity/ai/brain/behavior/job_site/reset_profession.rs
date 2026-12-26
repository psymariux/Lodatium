use std::sync::atomic::Ordering;

use lodatium_data::villager::VillagerProfession;

use super::super::super::VetoBackoff;
use super::super::super::memory::{MemoryStatus, types};
use super::super::super::sensing::DEFAULT_SCAN_RATE;
use super::super::OneShot;
use crate::entity::passive::villager::VillagerEntity;

#[must_use]
pub fn create() -> OneShot {
    let mut backoff = VetoBackoff::default();
    OneShot::new(
        "ResetProfession",
        vec![(types::JOB_SITE.id(), MemoryStatus::ValueAbsent)],
        move |tick| {
            let Some(villager) = tick.mob.cast_any().downcast_ref::<VillagerEntity>() else {
                return false;
            };
            let data = *villager
                .villager_data
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let profession = data.profession_enum();
            let can_be_fired =
                profession != VillagerProfession::None && profession != VillagerProfession::Nitwit;
            if !can_be_fired || villager.xp.load(Ordering::Relaxed) != 0 || data.level.0 > 1 {
                backoff.reset();
                return false;
            }
            // A vetoed reset is retried only after the cooldown.
            if !backoff.try_attempt(profession, tick.time, DEFAULT_SCAN_RATE) {
                return false;
            }
            tick.defer(|mob| {
                if let Some(villager) = mob.cast_any().downcast_ref::<VillagerEntity>()
                    && villager.change_career(VillagerProfession::None, "losing_job")
                {
                    mob.get_mob_entity().request_refresh_brain();
                }
            });
            true
        },
    )
}
