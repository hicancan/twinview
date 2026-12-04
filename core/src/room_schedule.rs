//! Published room bookings only: time-of-day appearance, not occupancy sensing.
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, FixedOffset, NaiveDate, Timelike};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_ROOM_LIGHT_BYTES: usize = 8 * 1024 * 1024;
const MINUTES: u16 = 1440;
const SCHEMA: &str = "twinview-room-lights/1";
const TIMEZONE: &str = "Asia/Shanghai";

/// Unknown includes unlisted rooms and missing dates. It renders unlit, but is
/// not evidence that a room is free, closed, or physically empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomLight {
    Unknown,
    Dark,
    Lit,
}

impl RoomLight {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Dark => "dark",
            Self::Lit => "lit",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    schema: String,
    timezone: String,
    rooms: Vec<String>,
    days: BTreeMap<String, Day>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Day {
    occupied: BTreeMap<String, Vec<[u16; 2]>>,
}

pub(crate) struct Moment {
    date: NaiveDate,
    minute: u16,
    pub(crate) utc_minute: i64,
}
impl Moment {
    pub(crate) fn parse(iso: &str) -> Result<Self> {
        let at =
            DateTime::parse_from_rfc3339(iso).context("expected RFC3339 room-light instant")?;
        // The published dates and clocks are campus-local, not device-local.
        let local = at.with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap());
        Ok(Self {
            date: local.date_naive(),
            minute: (local.hour() * 60 + local.minute()) as u16,
            utc_minute: at.timestamp().div_euclid(60),
        })
    }
}

/// A compact, caller-provided timetable in the canonical room ID namespace.
/// End minutes greater than 1440 are explicit reservations across midnight.
pub struct RoomLightSchedule {
    rooms: BTreeSet<String>,
    days: BTreeMap<NaiveDate, Day>,
}

impl RoomLightSchedule {
    pub fn from_json(json: &str) -> Result<Self> {
        ensure!(
            json.len() <= MAX_ROOM_LIGHT_BYTES,
            "room schedule exceeds byte limit"
        );
        let data: Wire = serde_json::from_str(json).context("decode room-light schedule")?;
        ensure!(
            data.schema == SCHEMA && data.timezone == TIMEZONE,
            "unsupported room-light schedule schema or timezone"
        );
        ensure!(
            data.rooms.len() < u16::MAX as usize && data.days.len() <= 370,
            "room-light schedule exceeds coverage limit"
        );
        let mut rooms = BTreeSet::new();
        for id in data.rooms {
            ensure!(
                !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control),
                "invalid canonical room id"
            );
            ensure!(rooms.insert(id), "duplicate canonical room id");
        }
        let mut days = BTreeMap::new();
        for (name, day) in data.days {
            let date =
                NaiveDate::parse_from_str(&name, "%Y-%m-%d").context("invalid room-light date")?;
            ensure!(
                date.format("%Y-%m-%d").to_string() == name,
                "noncanonical room-light date"
            );
            for (id, spans) in &day.occupied {
                ensure!(rooms.contains(id), "occupied room missing from room roster");
                ensure!(!spans.is_empty(), "empty occupied list");
                let mut previous_end = None;
                for &[start, end] in spans {
                    ensure!(
                        start < MINUTES
                            && start < end
                            && end <= 2 * MINUTES
                            && previous_end.is_none_or(|last| last < start),
                        "invalid or overlapping canonical room-light interval"
                    );
                    previous_end = Some(end);
                }
            }
            days.insert(date, day);
        }
        Ok(Self { rooms, days })
    }

    fn days_at(&self, at: &Moment) -> [(Option<&Day>, u16); 2] {
        [
            (self.days.get(&at.date), at.minute),
            (
                at.date.pred_opt().and_then(|day| self.days.get(&day)),
                MINUTES + at.minute,
            ),
        ]
    }

    pub fn state_at(&self, room: &str, iso: &str) -> Result<RoomLight> {
        let at = Moment::parse(iso)?;
        if !self.rooms.contains(room) {
            return Ok(RoomLight::Unknown);
        }
        let days = self.days_at(&at);
        for (day, minute) in days {
            if day
                .and_then(|day| day.occupied.get(room))
                .is_some_and(|spans| covers(spans, minute))
            {
                return Ok(RoomLight::Lit);
            }
        }
        Ok(if days[0].0.is_some() {
            RoomLight::Dark
        } else {
            RoomLight::Unknown
        })
    }

    pub(crate) fn index(&self, canonical: &[String]) -> BTreeMap<String, u16> {
        canonical
            .iter()
            .enumerate()
            .filter(|(_, id)| self.rooms.contains(*id))
            .filter_map(|(i, id)| {
                u16::try_from(i)
                    .ok()
                    .filter(|i| *i != u16::MAX)
                    .map(|i| (id.clone(), i))
            })
            .collect()
    }

    pub(crate) fn lit_at(&self, at: &Moment, index: &BTreeMap<String, u16>) -> BTreeMap<u16, u8> {
        let mut lit = BTreeMap::new();
        for (day, minute) in self.days_at(at) {
            if let Some(day) = day {
                for (id, spans) in &day.occupied {
                    if covers(spans, minute) {
                        if let Some(&index) = index.get(id) {
                            lit.insert(index, 1);
                        }
                    }
                }
            }
        }
        lit
    }
}

fn covers(spans: &[[u16; 2]], minute: u16) -> bool {
    let i = spans.partition_point(|s| s[0] <= minute);
    i != 0 && minute < spans[i - 1][1]
}

#[cfg(test)]
mod tests {
    use super::*;
    const FIXTURE: &str = r#"{
        "schema":"twinview-room-lights/1","timezone":"Asia/Shanghai",
        "rooms":["仙林/教甲-101","仙林/教甲-201"],
        "days":{
           "2026-12-03":{"occupied":{"仙林/教甲-101":[[1140,1200],[1410,1460]],"仙林/教甲-201":[[1120,1160]]}},
           "2026-12-05":{"occupied":{}}
        }
    }"#;
    #[test]
    fn room_state_boundaries_timezone_and_missing_coverage() {
        let s = RoomLightSchedule::from_json(FIXTURE).unwrap();
        let first = "仙林/教甲-101";
        let second = "仙林/教甲-201";
        for (time, wanted) in [
            ("2026-12-03T10:59:59Z", RoomLight::Dark),
            ("2026-12-03T11:00:00Z", RoomLight::Lit),
            ("2026-12-03T19:00:00+08:00", RoomLight::Lit),
            ("2026-12-03T19:59:59+08:00", RoomLight::Lit),
            ("2026-12-03T20:00:00+08:00", RoomLight::Dark),
            ("2026-12-04T00:19:59+08:00", RoomLight::Lit),
            ("2026-12-04T00:20:00+08:00", RoomLight::Unknown),
            ("2026-12-05T20:00:00+08:00", RoomLight::Dark),
        ] {
            assert_eq!(s.state_at(first, time).unwrap(), wanted, "{time}");
        }
        assert_eq!(
            s.state_at(second, "2026-12-04T00:01:00+08:00").unwrap(),
            RoomLight::Unknown
        );
        assert_eq!(
            s.state_at("other", "2026-12-03T19:00:00+08:00").unwrap(),
            RoomLight::Unknown
        );
        assert!(s.state_at(first, "2026-12-03T19:00:00").is_err());
        let index = s.index(&[second.into(), "missing".into(), first.into()]);
        let at = Moment::parse("2026-12-03T19:00:00+08:00").unwrap();
        assert_eq!(s.lit_at(&at, &index), BTreeMap::from([(0, 1), (2, 1)]));
    }

    #[test]
    fn rejects_ambiguous_or_unsafe_records() {
        assert!(RoomLightSchedule::from_json(&FIXTURE.replace("Asia/Shanghai", "UTC")).is_err());
        assert!(RoomLightSchedule::from_json(&FIXTURE.replace("1410,1460", "1199,1460")).is_err());
        assert!(
            RoomLightSchedule::from_json(&FIXTURE.replace("2026-12-03", "2026-02-30")).is_err()
        );
        assert!(RoomLightSchedule::from_json(&FIXTURE.replace("1120,1160", "1120,2881")).is_err());
        assert!(RoomLightSchedule::from_json(
            &FIXTURE.replace("\"occupied\":{}", "\"occupied\":{},\"teacher\":\"private\"")
        )
        .is_err());
    }
}
