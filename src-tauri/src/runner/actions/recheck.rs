// Same-frame evidence for a late servant response. Do not infer a missed tap
// from the Attack logo: JP can leave it visible behind the target picker.
use super::*;
use crate::screen::MasterSkillFrame as Frame;
use master::PanelIo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Evidence {
    Target,
    Dialog,
    Ready,
    Unknown,
}

fn classify(f: &Frame, expected: SkillPostTapExpectation) -> Evidence {
    if f.order_change == Some(true) {
        return Evidence::Unknown;
    }
    if f.dialog
        .as_ref()
        .and_then(classify_skill_use_dialog_probe)
        .is_some()
    {
        return Evidence::Dialog;
    }
    if matches!(expected, SkillPostTapExpectation::TargetPicker) && f.target == Some(true) {
        return Evidence::Target;
    }
    if f.clear_hud() && f.master_panel == Some(false) {
        Evidence::Ready
    } else {
        Evidence::Unknown
    }
}

pub(super) fn observe(
    io: &mut impl PanelIo,
    expected: SkillPostTapExpectation,
) -> AutomationResult<Evidence> {
    let deadline = io.now() + Duration::from_secs(2);
    let mut last: Option<Frame> = None;
    while !io.cancelled() && io.now() < deadline {
        let frame = io
            .read_panel(deadline.saturating_duration_since(io.now()))
            .recoverable()?;
        if io.cancelled() {
            break;
        }
        match frame {
            Ok(frame) => {
                if let Some(prev) = &last {
                    if frame.stream_id != prev.stream_id {
                        break;
                    }
                    let state = classify(&frame, expected);
                    if frame.newer_than(prev)
                        && state != Evidence::Unknown
                        && classify(prev, expected) == state
                    {
                        return Ok(state);
                    }
                }
                last = Some(frame);
            }
            Err(_) => last = None,
        }
        io.wait(SKILL_POLL_INTERVAL.min(deadline.saturating_duration_since(io.now())));
    }
    Ok(Evidence::Unknown)
}
