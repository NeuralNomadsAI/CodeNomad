use super::scroll_rail_to;
use rune::Tx;

#[cfg(test)]
mod tests;

/// Overrides a colliding same-frame programmatic rail scroll (or holds wheel ownership on the rail
/// while pagination or a distant jump is in flight) so multiple same-frame deltas accumulate onto
/// the pending jump and any pointer drift outside the rail hands off via
/// [`Tx::release_wheel_owner`].
#[derive(Default, Clone, Copy)]
pub struct RailWheelOverride {
    target: Option<f32>,
}

impl RailWheelOverride {
    pub fn clear_frame(&mut self) {
        self.target = None;
    }

    /// Whether local wheel coordinates `(x, y)` lie inside the rail's presented bounds
    /// (`at.drawn`, falling back to `at.viewport` before first draw).
    pub fn contains_point(at: rune::ScrollPos, x: f32, y: f32) -> bool {
        let w = if at.drawn[0] > 0.0 {
            at.drawn[0]
        } else {
            at.viewport[0]
        };
        let h = if at.drawn[1] > 0.0 {
            at.drawn[1]
        } else {
            at.viewport[1]
        };
        w <= 0.0 || h <= 0.0 || (x >= 0.0 && y >= 0.0 && x <= w && y <= h)
    }

    pub fn apply(
        &mut self,
        programmatic: &mut Option<f32>,
        at: rune::ScrollPos,
        event: rune::WheelEvent,
        tx: &mut Tx,
    ) -> bool {
        self.apply_inner(programmatic, at, event, false, tx)
    }

    pub fn apply_claiming(
        &mut self,
        programmatic: &mut Option<f32>,
        at: rune::ScrollPos,
        event: rune::WheelEvent,
        tx: &mut Tx,
    ) -> bool {
        self.apply_inner(programmatic, at, event, true, tx)
    }

    fn apply_inner(
        &mut self,
        programmatic: &mut Option<f32>,
        at: rune::ScrollPos,
        event: rune::WheelEvent,
        claim: bool,
        tx: &mut Tx,
    ) -> bool {
        if !Self::contains_point(at, event.x, event.y) {
            self.target = None;
            tx.release_wheel_owner();
            return false;
        }
        let base = if event.dy != 0.0 && programmatic.take().is_some() {
            at.offset[1]
        } else if let Some(target) = self.target.filter(|_| event.dy != 0.0) {
            target
        } else if claim && event.dy != 0.0 {
            self.target.unwrap_or(at.offset[1])
        } else {
            return false;
        };
        let target = (base - event.dy).clamp(0.0, at.max[1].max(0.0));
        self.target = Some(target);
        scroll_rail_to(target, tx);
        true
    }
}
