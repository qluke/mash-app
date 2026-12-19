//! JP friend points only. Probe all controls on the same captured frame.
//! Treat a decision as irreversible, even if the following frame is stale.
use super::{home_reference::capture_frame, *};
use crate::screen::NormRect;
use std::path::Path;

const HOME: &str = "FriendPointSummonMain";
const CONFIRM: &str = "FriendPointSummonConfirmation";
const RESULT: &str = "FriendPointSummonResult";
const ANIMATION: &str = "FriendPointSummonAnimation";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Home,
    Confirm,
    Results,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Home,
    Verified,
    Dialog,
    Again,
    Last,
    Other,
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Wait,
    Open,
    Decide,
    Skip,
    StopDialog,
    Count { again: bool },
}

struct Plan {
    phase: Phase,
    last: View,
    stable: u8,
    repeat: bool,
    left_previous: bool,
}

impl Plan {
    fn new() -> Self {
        Self {
            phase: Phase::Home,
            last: View::Other,
            stable: 0,
            repeat: false,
            left_previous: false,
        }
    }

    fn enter(&mut self, phase: Phase) {
        self.phase = phase;
        self.stable = 0;
    }

    fn observe(&mut self, view: View) -> Action {
        self.stable = if self.last == view {
            self.stable.saturating_add(1)
        } else {
            1
        };
        self.last = view;
        if view == View::Dialog && self.stable >= 3 {
            return Action::StopDialog;
        }
        match (self.phase, view) {
            (Phase::Home, View::Home) if self.stable >= REQUIRED_STABLE_MATCHES => {
                self.enter(Phase::Confirm);
                Action::Open
            }
            (Phase::Confirm, View::Verified) if self.stable >= REQUIRED_STABLE_MATCHES => {
                self.left_previous = !self.repeat;
                self.enter(Phase::Results);
                Action::Decide
            }
            (Phase::Results, View::Other) => {
                if self.stable >= REQUIRED_STABLE_MATCHES {
                    self.left_previous = true;
                }
                Action::Skip
            }
            (Phase::Results, View::Again | View::Last) if self.left_previous => {
                let again = view == View::Again;
                let required = if again {
                    REQUIRED_STABLE_MATCHES
                } else {
                    RESULT_SETTLE_CHECKS
                };
                if self.stable < required {
                    return Action::Wait;
                }
                self.repeat = true;
                self.enter(Phase::Confirm);
                Action::Count { again }
            }
            _ => Action::Wait,
        }
    }
}

fn capacity_warning(text: &str) -> bool {
    let s: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    [
        "サーヴァント",
        "概念礼装",
        "コマンドコード",
        "所持枠",
        "所持数",
    ]
    .iter()
    .any(|w| s.contains(w))
        && ["上限", "超え", "いっぱい", "空きが", "空き枠", "所持でき"]
            .iter()
            .any(|w| s.contains(w))
}

impl FriendPointSummonRunner {
    fn jp_view(&mut self, frame: &Path) -> AutomationResult<(View, Option<Point>)> {
        let mut hit = |name: &str| -> AutomationResult<Option<Point>> {
            let found =
                self.sidecar()
                    .find_element_by_name(Some(frame), "FriendPointSummon", name)?;
            Ok(found.found.then_some(Point::new(found.x, found.y)))
        };
        if let Some(p) = hit("decide")? {
            // A 10-pull has the same settings and decision buttons.
            if (0.55..0.76).contains(&p.x)
                && (0.68..0.87).contains(&p.y)
                && hit("currency")?.is_some()
                && hit("price")?.is_some()
                && hit("count")?.is_some()
                && hit("settings")?.is_some()
            {
                return Ok((View::Verified, Some(p)));
            }
            return Ok((View::Dialog, None));
        }
        if hit("popup")?.is_some() || hit("close")?.is_some() {
            return Ok((View::Dialog, None));
        }
        if let Some(p) = hit("hundred")? {
            if hit("cost")?.is_some() {
                return Ok((View::Home, Some(p)));
            }
        }
        if let Some(p) = hit("again")? {
            if hit("result")?.is_some() || hit("formation")?.is_some() {
                return Ok((View::Again, Some(p)));
            }
        }
        if hit("result")?.is_some() && hit("formation")?.is_some() {
            return Ok((View::Last, None));
        }
        Ok((View::Other, None))
    }

    fn jp_full(&mut self, frame: &Path) -> bool {
        let region = NormRect {
            x: 0.12,
            y: 0.08,
            w: 0.76,
            h: 0.78,
        };
        self.sidecar()
            .ocr_region(Some(frame), region)
            .is_ok_and(|ocr| capacity_warning(&ocr.full_text))
    }

    pub(super) fn run_jp(&mut self) -> AutomationResult<()> {
        self.options.validate_jp()?;
        self.emit(HOME, "日服友情点百连已启动，满仓时停止");
        let mut plan = Plan::new();
        let mut started = Instant::now();
        let mut next_skip = started;
        let mut next_ocr = started + Duration::from_secs(2);
        let mut size = None;
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                self.transition(LifecycleEvent::StopRequested);
                self.emit("", "日服友情点召唤已停止");
                return Ok(());
            }
            let elapsed = started.elapsed();
            match plan.phase {
                Phase::Home if elapsed >= Duration::from_secs(10) => {
                    return Err("未检测到日服友情池的「100回召喚」和 20,000 友情点费用，请检查免费十连、余额和当前卡池".into());
                }
                Phase::Confirm if elapsed >= Duration::from_secs(15) => {
                    return Err("未确认 20,000 友情点百连，已停止。请检查仓库、余额或弹窗".into());
                }
                Phase::Results if elapsed >= ANIMATION_TIMEOUT => {
                    return Err("等待日服召唤结果超时，未再次提交，请检查游戏画面".into());
                }
                _ => {}
            }
            let frame = capture_frame(self.sidecar())?;
            if *size.get_or_insert(frame.size) != frame.size {
                return Err("画面尺寸已变化，请检查游戏后重新启动任务".into());
            }
            let path = frame.frame.path();
            let (view, target) = self.jp_view(path)?;
            let action = plan.observe(view);
            if action == Action::StopDialog
                || (view == View::Other && Instant::now() >= next_ocr && plan.phase != Phase::Home)
            {
                if self.jp_full(path) {
                    self.finish("仓库已满，已停止召唤，请手动整理");
                    return Ok(());
                }
                next_ocr = Instant::now() + Duration::from_secs(5);
                if action == Action::StopDialog {
                    return Err(
                        "发现未确认的日服弹窗，已停止。请检查仓库、友情点余额和召唤次数".into(),
                    );
                }
                // Do not act on a frame that may have gone stale during OCR.
                thread::sleep(POLL_INTERVAL);
                continue;
            }
            let tap = match action {
                Action::Open => Some((HOME, "点击日服友情池「100回召喚」")),
                Action::Decide => Some((CONFIRM, "已复核 20,000 友情点及 100 回，点击「決定」")),
                Action::Count { again } => {
                    self.complete_batch();
                    if self.options.reached(self.completed_batches) {
                        self.finish("已达到设定批次");
                        return Ok(());
                    }
                    if !again {
                        self.finish("结果页已无继续百连按钮");
                        return Ok(());
                    }
                    Some((RESULT, "点击「続けて100回召喚」"))
                }
                Action::Skip if Instant::now() >= next_skip => {
                    if !self.tap_detected(ANIMATION, SKIP_ANIMATION_BUTTON) {
                        return Ok(());
                    }
                    next_skip = Instant::now() + SKIP_TAP_INTERVAL;
                    None
                }
                _ => None,
            };
            if let Some((screen, message)) = tap {
                let point = target.ok_or("未取得有效的日服召唤按钮位置")?;
                if !self.tap_detected(screen, point) {
                    return Ok(());
                }
                self.emit(screen, message);
                started = Instant::now();
                next_skip = started + Duration::from_millis(800);
                next_ocr = started + Duration::from_secs(2);
            }
            thread::sleep(POLL_INTERVAL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn submitted() -> Plan {
        let mut p = Plan::new();
        assert_eq!(p.observe(View::Verified), Action::Wait);
        assert_eq!(p.observe(View::Home), Action::Wait);
        assert_eq!(p.observe(View::Home), Action::Open);
        assert_eq!(p.observe(View::Verified), Action::Wait);
        assert_eq!(p.observe(View::Other), Action::Wait);
        assert_eq!(p.observe(View::Verified), Action::Wait);
        assert_eq!(p.observe(View::Verified), Action::Decide);
        p
    }

    #[test]
    fn no_second_decision_when_dialog_stalls() {
        let mut p = submitted();
        for _ in 0..10 {
            assert_eq!(p.observe(View::Verified), Action::Wait);
        }
        assert_eq!(p.observe(View::Other), Action::Skip);
        assert_eq!(p.observe(View::Again), Action::Wait);
        assert_eq!(p.observe(View::Again), Action::Count { again: true });
        let single: SummonOptions = serde_json::from_str(r#"{"batchLimit":1}"#).unwrap();
        assert!(single.reached(1));
    }

    #[test]
    fn repeated_batches_must_leave_previous_results() {
        let mut p = submitted();
        for _ in 0..3 {
            assert_eq!(p.observe(View::Other), Action::Skip);
            assert_eq!(p.observe(View::Other), Action::Skip);
            assert_eq!(p.observe(View::Again), Action::Wait);
            assert_eq!(p.observe(View::Again), Action::Count { again: true });
            assert_eq!(p.observe(View::Verified), Action::Wait);
            assert_eq!(p.observe(View::Verified), Action::Decide);
            for _ in 0..30 {
                assert_eq!(p.observe(View::Again), Action::Wait);
            }
        }
        assert!(!SummonOptions::default().reached(3));
    }

    #[test]
    fn no_continue_button_finishes_only_on_stable_result() {
        let mut p = submitted();
        for _ in 1..RESULT_SETTLE_CHECKS {
            assert_eq!(p.observe(View::Last), Action::Wait);
        }
        assert_eq!(p.observe(View::Last), Action::Count { again: false });
    }

    #[test]
    fn inventory_never_sells_and_modal_never_confirms() {
        for json in [
            r#"{"cleanupOnly":true}"#,
            r#"{"sellServants":true}"#,
            r#"{"emberStars":[3]}"#,
            r#"{"craftMode":"fast"}"#,
        ] {
            let options: SummonOptions = serde_json::from_str(json).unwrap();
            assert!(options.validate_jp().is_err());
        }
        let mut p = Plan::new();
        p.observe(View::Home);
        p.observe(View::Home);
        assert_eq!(p.observe(View::Dialog), Action::Wait);
        assert_eq!(p.observe(View::Dialog), Action::Wait);
        assert_eq!(p.observe(View::Dialog), Action::StopDialog);
        assert!(capacity_warning("サーヴァントの所持数が上限に達しました"));
        assert!(capacity_warning("概念礼装の所持枠がいっぱいです"));
        assert!(!capacity_warning("フレンドポイント所持上限"));
    }
}
