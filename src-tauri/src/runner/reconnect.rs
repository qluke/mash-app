//! Limited JP retry handling. The battle worker remains cancellable between
//! normal polls; nothing here repeats quest start, refills AP or replays skills.
use super::*;

const RETRY_SECONDS: [u64; 5] = [3, 5, 10, 10, 10];
const DIALOG: &str = "DownloadRetry";

#[derive(Default)]
pub(super) struct LoadRecovery {
    attempts: usize,
    next_check: Option<Instant>,
    // The worker can also be started directly on a loading screen.
    unguarded_extension_used: bool,
}

#[derive(Debug, PartialEq)]
enum RetryStep {
    FirstSeen,
    Wait,
    Verify(usize),
    Exhausted,
}

impl LoadRecovery {
    fn dialog(&mut self, now: Instant) -> RetryStep {
        let Some(due) = self.next_check else {
            self.next_check = Some(now + Duration::from_secs(RETRY_SECONDS[0]));
            return RetryStep::FirstSeen;
        };
        if now < due {
            return RetryStep::Wait;
        }
        if self.attempts == RETRY_SECONDS.len() {
            return RetryStep::Exhausted;
        }
        // Bound verification rounds too, even when the popup flickers.
        self.attempts += 1;
        let delay = RETRY_SECONDS.get(self.attempts).copied().unwrap_or(3);
        self.next_check = Some(now + Duration::from_secs(delay));
        RetryStep::Verify(self.attempts)
    }

    fn observe_progress(&mut self, screen: Screen, awaiting_load: bool) {
        // During quest entry only a real load destination closes the episode.
        if awaiting_load && !matches!(screen, Screen::Battle | Screen::Attack | Screen::APRecovery)
        {
            return;
        }
        // A few frames of loading in between failures are not a reconnection.
        if !matches!(
            screen,
            Screen::Unknown | Screen::BattleLoading | Screen::DownloadRetry
        ) {
            *self = Self::default();
        }
    }
}

impl Runner {
    pub(super) fn handle_load_recovery(
        &mut self,
        screen: Screen,
        recovery: &mut LoadRecovery,
        unknown_count: &mut u32,
    ) -> AutomationResult<bool> {
        recovery.observe_progress(
            screen,
            matches!(self.battle.flow, BattleFlowState::AwaitingBattleLoad { .. }),
        );
        match screen {
            Screen::DownloadRetry => {
                match recovery.dialog(Instant::now()) {
                    RetryStep::FirstSeen => {
                        self.emit_warn(DIALOG, "日服下载连接中断，3 秒后复核重试按钮");
                        // Also give a manual recovery a fresh loading window.
                        self.battle.restart_load_wait(Instant::now());
                        *unknown_count = 0;
                    }
                    RetryStep::Wait => {}
                    RetryStep::Verify(number) => {
                        if let Some(target) = self.verified_download_retry()? {
                            if !self.is_cancelled() && self.tap_at(DIALOG, target) {
                                self.battle.restart_load_wait(Instant::now());
                                *unknown_count = 0;
                                self.emit_warn(
                                    DIALOG,
                                    &format!(
                                        "已点击右侧「やり直す」重试连接（{number}/{}）",
                                        RETRY_SECONDS.len()
                                    ),
                                );
                            }
                        } else {
                            self.emit(DIALOG, "断线弹窗复核未通过，本轮不点击");
                        }
                    }
                    RetryStep::Exhausted => {
                        return Err(
                            "日服下载连接仍中断，已达到 5 轮重试上限，停止并保留当前画面".into(),
                        );
                    }
                }
                Ok(true)
            }
            Screen::BattleLoading => {
                if self.handle_battle_load_screen(screen)? {
                    return Ok(true);
                }
                // No start tap was observed (e.g. automation started mid-load).
                // Avoid generic Unknown handling, which may tap to skip a popup.
                *unknown_count += 1;
                if *unknown_count >= self.config.unknown_screen_timeout_count {
                    if recovery.unguarded_extension_used {
                        return Err("重新等待加载画面超时，已停止".into());
                    }
                    *unknown_count = 0;
                    recovery.unguarded_extension_used = true;
                    self.emit_warn("BattleLoading", "加载超时，重新等待战斗画面（1/1）");
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn verified_download_retry(&mut self) -> AutomationResult<Option<Point>> {
        // Re-read after the delay. Match the communication text AND the retry
        // label on the same frame from which the tap target is obtained.
        let frame = tempfile::tempdir().context("创建断线弹窗复核目录")?;
        let path = frame.path().join("retry.png");
        std::fs::write(&path, self.sidecar().get_frame_png(0.0)?).context("读取断线弹窗画面")?;
        if self.sidecar().detect(Some(&path))? != Screen::DownloadRetry {
            return Ok(None);
        }
        let button = self
            .sidecar()
            .find_element_by_name(Some(&path), DIALOG, "retry")?;
        Ok(retry_target(button.found, button.x, button.y))
    }
}

fn retry_target(found: bool, x: f64, y: f64) -> Option<Point> {
    // Interior of the right-hand control, never the left-hand exit button.
    (found && (0.59..=0.72).contains(&x) && (0.755..=0.81).contains(&y)).then(|| Point::new(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_back_off_and_stop_even_if_the_dialog_returns_after_loading() {
        let mut tracker = LoadRecovery::default();
        let start = Instant::now();
        assert_eq!(tracker.dialog(start), RetryStep::FirstSeen);
        for (index, secs) in [3, 8, 18, 28, 38].into_iter().enumerate() {
            let due = start + Duration::from_secs(secs);
            assert_eq!(
                tracker.dialog(due - Duration::from_millis(1)),
                RetryStep::Wait
            );
            assert_eq!(tracker.dialog(due), RetryStep::Verify(index + 1));
            tracker.observe_progress(Screen::Unknown, false);
            tracker.observe_progress(Screen::BattleLoading, true);
            tracker.observe_progress(Screen::TeamConfirm, true);
        }
        assert_eq!(
            tracker.dialog(start + Duration::from_secs(41)),
            RetryStep::Exhausted
        );
        tracker.observe_progress(Screen::Battle, true);
        assert_eq!(
            tracker.dialog(start + Duration::from_secs(42)),
            RetryStep::FirstSeen
        );
    }

    #[test]
    fn retry_must_be_present_and_in_the_right_hand_button() {
        assert!(retry_target(true, 0.655, 0.782).is_some());
        assert!(retry_target(false, 0.655, 0.782).is_none());
        assert!(retry_target(true, 0.346, 0.782).is_none());
        assert!(retry_target(true, 0.655, 0.3).is_none());
    }
}
