mod grouping;
mod live_streaming;
mod search_and_anchors;
mod summaries_and_locales;

use super::*;

fn settle(rt: &mut rune::Runtime<State>) {
    for _ in 0..240 {
        let active = rt.frame(1.0 / 60.0);
        if !active && !rt.animating {
            return;
        }
    }
    panic!("runtime did not settle within 240 frames");
}
