//! Profiles: lighting that switches itself on while a game or program runs,
//! or at certain times, and gives way again afterwards.

use crate::programs::Program;
use serde::{Deserialize, Serialize};

pub const DAY: u16 = 24 * 60;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "when", rename_all = "lowercase")]
pub enum Trigger {
    /// Anything started by a game launcher.
    Game,
    Steam {
        name: String,
        app: u32,
    },
    Program {
        name: String,
        /// Names it runs under, in lower case.
        programs: Vec<String>,
        /// ID of its desktop file without the ending.
        #[serde(default)]
        desktop: Option<String>,
    },
    /// Minutes after midnight. Ends the next day when `to` comes first.
    Time {
        from: u16,
        to: u16,
        /// Monday first: the days it starts on.
        days: [bool; 7],
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lighting {
    Off,
    /// By `Scene::id`.
    Scene(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub on: bool,
    pub trigger: Trigger,
    pub lighting: Lighting,
}

/// A moment as profiles see it.
#[derive(Clone, Copy, Debug)]
pub struct Now {
    /// 0 is Monday.
    pub weekday: usize,
    pub minute: u16,
}

impl Trigger {
    pub fn is_time(&self) -> bool {
        matches!(self, Trigger::Time { .. })
    }

    pub fn matches(&self, now: Now, running: &[Program]) -> bool {
        match self {
            Trigger::Game => running.iter().any(|p| p.game),
            Trigger::Steam { app, .. } => running.iter().any(|p| p.steam == Some(*app)),
            Trigger::Program { programs, desktop, .. } => {
                running.iter().any(|p| programs.iter().any(|n| p.names.contains(n)) || desktop.as_ref().is_some_and(|d| p.belongs_to(d)))
            }
            Trigger::Time { from, to, days } => {
                let (today, yesterday) = (days[now.weekday % 7], days[(now.weekday + 6) % 7]);
                if from < to {
                    today && (*from..*to).contains(&now.minute)
                } else {
                    (today && now.minute >= *from) || (yesterday && now.minute < *to)
                }
            }
        }
    }
}

/// The profile that should be active. Games and programs go before times,
/// otherwise the first in the list wins.
pub fn pick<'a>(profiles: &'a [Profile], usable: impl Fn(&Profile) -> bool, now: Now, running: &[Program]) -> Option<&'a Profile> {
    let find = |time: bool| profiles.iter().find(|p| p.on && p.trigger.is_time() == time && usable(p) && p.trigger.matches(now, running));
    find(false).or_else(|| find(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(weekday: usize, hour: u16, minute: u16) -> Now {
        Now { weekday, minute: hour * 60 + minute }
    }

    #[test]
    fn times_cross_midnight_on_the_right_days() {
        // Fridays 22:00 to 07:00.
        let mut days = [false; 7];
        days[4] = true;
        let night = Trigger::Time { from: 22 * 60, to: 7 * 60, days };
        assert!(!night.matches(at(4, 21, 59), &[]));
        assert!(night.matches(at(4, 22, 0), &[]));
        assert!(night.matches(at(5, 6, 59), &[]));
        assert!(!night.matches(at(5, 7, 0), &[]));
        assert!(!night.matches(at(4, 3, 0), &[]), "Thursday's night isn't included");
        assert!(!night.matches(at(5, 23, 0), &[]));

        let work = Trigger::Time { from: 9 * 60, to: 17 * 60, days: [true; 7] };
        assert!(work.matches(at(6, 9, 0), &[]) && !work.matches(at(6, 17, 0), &[]));
        // The same time twice means around the clock.
        let sunday = Trigger::Time { from: 0, to: 0, days: std::array::from_fn(|d| d == 6) };
        assert!(sunday.matches(at(6, 12, 0), &[]) && !sunday.matches(at(0, 0, 0), &[]));
    }

    #[test]
    fn programs_go_before_times() {
        let profile = |id: &str, trigger| Profile { id: id.into(), name: id.into(), on: true, trigger, lighting: Lighting::Off };
        let mut all = vec![
            profile("day", Trigger::Time { from: 0, to: 0, days: [true; 7] }),
            profile("game", Trigger::Game),
            profile("hades", Trigger::Steam { name: "Hades".into(), app: 1145360 }),
        ];
        let running = [Program { game: true, steam: Some(1145360), ..Default::default() }];
        let id = |all: &[Profile], r: &[Program]| pick(all, |_| true, at(0, 1, 0), r).map(|p| p.id.clone());
        assert_eq!(id(&all, &running).as_deref(), Some("game"));
        assert_eq!(id(&all, &[]).as_deref(), Some("day"));
        all[1].on = false;
        assert_eq!(id(&all, &running).as_deref(), Some("hades"));
        assert!(pick(&all, |_| false, at(0, 1, 0), &running).is_none());
    }
}
