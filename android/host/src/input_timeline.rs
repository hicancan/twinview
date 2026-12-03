//! Keep the timestamps of Android contacts even if a surface takes longer
//! than a gesture to present. Recognition and held state still belong to H2.
use twinview::input::{InputController, InputEvent, InputFrame};

const TICK_MS: f64 = 25.;
const BACKLOG_MS: f64 = 2_000.;

#[derive(Default)]
pub(crate) struct InputTimeline {
    presented_ms: Option<f64>,
    queued_from_ms: Option<f64>,
    queued_until_ms: Option<f64>,
    active: bool,
}

pub(crate) struct Ticks {
    next: Option<f64>,
    end: f64,
}

impl Iterator for Ticks {
    type Item = f64;

    fn next(&mut self) -> Option<f64> {
        let at = self.next?;
        self.next = (at < self.end).then(|| (at + TICK_MS).min(self.end));
        Some(at)
    }
}

impl InputTimeline {
    pub(crate) fn enqueue(&mut self, input: &mut InputController, event: InputEvent, at: f64) {
        if !at.is_finite() || at < 0. {
            return;
        }
        let at = at
            .max(self.presented_ms.unwrap_or(at))
            .max(self.queued_until_ms.unwrap_or(at));
        if input.push(event, at) {
            self.queued_from_ms.get_or_insert(at);
            self.queued_until_ms = Some(at);
        }
    }

    /// Idle repaint and the original map path stay one tick per presentation.
    /// Beyond a suspend-sized gap, drain at the current time instead of
    /// accumulating old movement or trying to repay missed frames.
    pub(crate) fn begin(&mut self, now: f64, walking: bool) -> (Ticks, bool) {
        let previous = self.presented_ms.unwrap_or(now);
        let end = previous.max(now);
        let gap = end - previous;
        let suspended = gap > BACKLOG_MS;
        let start = if walking && !suspended && self.active {
            previous
        } else if walking && !self.active {
            // A fresh gesture can begin after a long idle, between two presents.
            // Don't fill the idle gap; retain only a bounded, recent contact.
            self.queued_from_ms
                .filter(|&first| first >= end - BACKLOG_MS && first <= end)
                .unwrap_or(end)
        } else {
            end
        };
        let next = if start > previous {
            start
        } else {
            (previous + TICK_MS).min(end)
        };
        self.presented_ms = Some(end);
        if self.queued_until_ms.is_some_and(|time| time <= end) {
            self.queued_from_ms = None;
            self.queued_until_ms = None;
        } else if self.queued_from_ms.is_some_and(|time| time <= end) {
            // Newer samples stay pending, but never rewind a processed interval.
            self.queued_from_ms = Some(end);
        }
        (
            Ticks {
                next: Some(next),
                end,
            },
            suspended,
        )
    }

    pub(crate) fn finish(&mut self, active: bool) {
        self.active = active;
    }

    pub(crate) fn wants_frame(&self) -> bool {
        self.active || self.queued_until_ms.is_some()
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Shared H2's pointer active bit is not a key/controller-held bit.
pub(crate) fn has_held_walk(input: &InputFrame) -> bool {
    input.walk.move_axis != [0., 0.] || input.walk.look_degrees != [0., 0.]
}

#[cfg(test)]
mod tests {
    use super::*;
    use twinview::input::{InputContext, PointerDevice, PointerPhase};

    fn context() -> InputContext {
        InputContext {
            viewport: [400., 566.],
            bearing: 0.,
            first_person_weight: 1.,
        }
    }

    fn thumb(phase: PointerPhase, point: [f64; 2]) -> InputEvent {
        InputEvent::Pointer {
            id: 0,
            device: PointerDevice::Touch,
            phase,
            point,
            modifiers: Default::default(),
            token: 1,
        }
    }

    #[test]
    fn a_whole_contact_between_presents_is_not_drained_as_released() {
        let mut timeline = InputTimeline::default();
        let mut input = InputController::default();
        let start = timeline.begin(1000., true).0.next().unwrap();
        input.frame(context(), start);
        for (t, e) in [
            (1025., thumb(PointerPhase::Down, [50., 200.])),
            (1080., thumb(PointerPhase::Move, [50., 150.])),
            (1250., thumb(PointerPhase::Up, [50., 150.])),
        ] {
            timeline.enqueue(&mut input, e, t);
        }
        let rows: Vec<_> = timeline
            .begin(1400., true)
            .0
            .map(|time| (time, input.frame(context(), time)))
            .collect();
        let held: Vec<_> = rows.iter().filter(|(_, f)| has_held_walk(f)).collect();
        assert!(held.len() >= 6);
        assert!(held
            .iter()
            .all(|(t, f)| *t >= 1080. && *t < 1250. && f.walk.move_axis[1] > 0.8));
        assert!(rows
            .iter()
            .filter(|(t, _)| *t >= 1250.)
            .all(|(_, f)| !has_held_walk(f)));
        timeline.finish(rows.last().unwrap().1.active);
        assert!(!timeline.wants_frame());
    }

    #[test]
    fn horizontal_look_is_consumed_once_and_cancel_releases_axes() {
        let mut timeline = InputTimeline::default();
        let mut input = InputController::default();
        input.frame(context(), timeline.begin(1000., true).0.next().unwrap());
        for (t, e) in [
            (1025., thumb(PointerPhase::Down, [270., 165.])),
            (1080., thumb(PointerPhase::Move, [340., 165.])),
            (1225., thumb(PointerPhase::Up, [340., 165.])),
        ] {
            timeline.enqueue(&mut input, e, t);
        }
        let rows: Vec<_> = timeline
            .begin(1280., true)
            .0
            .map(|t| input.frame(context(), t))
            .collect();
        let looks: Vec<_> = rows
            .iter()
            .filter(|f| f.walk.look_degrees[0] != 0.)
            .collect();
        assert_eq!(looks.len(), 1);
        assert!(looks[0].walk.look_degrees[0].abs() > 5.);
        assert_eq!(looks[0].walk.look_degrees[1], 0.);
        timeline.enqueue(&mut input, thumb(PointerPhase::Down, [50., 200.]), 1300.);
        timeline.enqueue(&mut input, thumb(PointerPhase::Move, [50., 145.]), 1330.);
        timeline.enqueue(&mut input, InputEvent::Cancel, 1390.);
        let rows: Vec<_> = timeline
            .begin(1450., true)
            .0
            .map(|t| (t, input.frame(context(), t)))
            .collect();
        assert!(rows.iter().any(|(_, f)| f.walk.move_axis[1] > 0.8));
        assert!(rows
            .iter()
            .filter(|(t, _)| *t >= 1390.)
            .all(|(_, f)| !has_held_walk(f) && !f.active));
    }

    #[test]
    fn idle_and_suspend_do_not_repay_a_backlog() {
        let mut timeline = InputTimeline::default();
        assert_eq!(
            timeline.begin(1000., true).0.collect::<Vec<_>>(),
            vec![1000.]
        );
        assert_eq!(
            timeline.begin(2200., true).0.collect::<Vec<_>>(),
            vec![2200.]
        );
        timeline.finish(true);
        assert_eq!(timeline.begin(4200., true).0.count(), 80);
        let (ticks, suspended) = timeline.begin(60_000., true);
        assert!(suspended);
        assert_eq!(ticks.collect::<Vec<_>>(), vec![60_000.]);
        timeline.reset();
        assert!(!timeline.wants_frame());
    }

    #[test]
    fn a_recent_contact_after_idle_keeps_only_its_own_timeline() {
        let mut timeline = InputTimeline::default();
        let mut input = InputController::default();
        input.frame(context(), timeline.begin(1000., true).0.next().unwrap());
        for (time, event) in [
            (38_900., thumb(PointerPhase::Down, [50., 200.])),
            (38_950., thumb(PointerPhase::Move, [50., 145.])),
            (39_100., thumb(PointerPhase::Up, [50., 145.])),
        ] {
            timeline.enqueue(&mut input, event, time);
        }
        let (ticks, suspended) = timeline.begin(39_250., true);
        assert!(suspended);
        let rows: Vec<_> = ticks
            .map(|time| (time, input.frame(context(), time)))
            .collect();
        assert_eq!(rows.first().unwrap().0, 38_900.);
        assert_eq!(rows.last().unwrap().0, 39_250.);
        assert!(rows.iter().filter(|(_, f)| has_held_walk(f)).count() >= 6);
        assert!(!has_held_walk(&rows.last().unwrap().1));
    }

    #[test]
    fn a_nonpointer_axis_keeps_the_clock_live_until_neutral() {
        let mut timeline = InputTimeline::default();
        let mut input = InputController::default();
        input.frame(context(), timeline.begin(1000., true).0.next().unwrap());
        timeline.enqueue(
            &mut input,
            InputEvent::Controller {
                move_axis: [0., 1.],
                look_axis: [0., 0.],
                boost: false,
            },
            1020.,
        );
        let active = input.frame(context(), timeline.begin(1030., true).0.last().unwrap());
        assert!(!active.active);
        assert!(has_held_walk(&active));
        timeline.finish(active.active || has_held_walk(&active));
        assert!(timeline.wants_frame());
        timeline.enqueue(
            &mut input,
            InputEvent::Controller {
                move_axis: [0., 0.],
                look_axis: [0., 0.],
                boost: false,
            },
            1040.,
        );
        let ended = input.frame(context(), timeline.begin(1055., true).0.last().unwrap());
        timeline.finish(ended.active || has_held_walk(&ended));
        assert!(!timeline.wants_frame());
    }
}
