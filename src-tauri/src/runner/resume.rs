//! Profile-local checkpoints for regular desktop runs. Never dispatch a device
//! action from disk. The normal runner owns screen recognition and all taps.
use super::progress::RoundSettlement;
use super::*;
use crate::storage::{read_json_or_default, write_json_atomic};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase {
    #[default]
    Ready,
    Waiting,
    CheckSkill,
    TargetSent,
    Accepted,
    Cards,
    Submitted,
    Manual,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Cursor {
    pub scene: usize,
    pub turn: usize,
    pub next: usize,
    pub phase: Phase,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Checkpoint {
    id: String,
    signature: String,
    pub progress: BattleRunProgressEvent,
    cursor: Option<Cursor>,
    round: RoundSettlement,
    pending_ap: Option<ApRecoveryItem>,
    ce_count: u32,
    members: Option<[Option<PartyMemberRuntime>; 6]>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResumeInfo {
    id: String,
    progress: BattleRunProgressEvent,
    cursor: Option<Cursor>,
}

pub(crate) struct Journal {
    path: PathBuf,
    data: Checkpoint,
    last: Option<Checkpoint>,
    restoring: bool,
}

impl Journal {
    pub(crate) fn new(
        root: &Path,
        project: &crate::Project,
        scenes: &[BattleScene],
        server: Server,
        device: &crate::device::DeviceTarget,
    ) -> Result<Self, String> {
        // Normalize map ordering before matching a newly loaded project.
        let value =
            serde_json::to_value((server, device, project, scenes)).map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
        let signature = format!("{:x}", Sha256::digest(bytes));
        let key = format!("{:x}", Sha256::digest(project.id.as_bytes()));
        Ok(Self {
            path: root.join("battle-resume").join(format!("{key}.json")),
            data: Checkpoint {
                id: uuid::Uuid::new_v4().to_string(),
                signature,
                ..Default::default()
            },
            last: None,
            restoring: false,
        })
    }
    fn load(&self) -> Result<Option<Checkpoint>, String> {
        let saved: Option<Checkpoint> = read_json_or_default(&self.path, "战斗断点")?;
        Ok(saved.filter(|d| {
            d.signature == self.data.signature
                && d.progress
                    .max_runs
                    .is_none_or(|max| d.progress.completed_runs < max)
        }))
    }
    pub(crate) fn info(&self) -> Result<Option<ResumeInfo>, String> {
        Ok(self.load()?.map(|d| ResumeInfo {
            id: d.id,
            progress: d.progress,
            cursor: d.cursor,
        }))
    }
    pub(crate) fn restore(&mut self, id: &str) -> Result<(), String> {
        let prior = self
            .load()?
            .filter(|d| d.id == id)
            .ok_or("断点已变化，或队伍、设备、运行设置与断点不符。请重新选择任务。")?;
        if prior.cursor.is_some_and(|c| c.phase == Phase::Manual) {
            return Err("上次中断于令咒、换人或多选操作，请先人工核对画面，不能自动重放。".into());
        }
        self.data = Checkpoint {
            id: self.data.id.clone(),
            ..prior
        };
        // The UI asks the user to finish this exact no-target skill first
        // because the HUD alone cannot distinguish a missed tap from a cast.
        if let Some(c) = self.data.cursor.as_mut() {
            if c.phase == Phase::CheckSkill {
                c.phase = Phase::Accepted;
            }
        }
        self.restoring = true;
        Ok(())
    }
    fn persist(&mut self) -> Result<(), String> {
        if self.last.as_ref() == Some(&self.data) {
            return Ok(());
        }
        write_json_atomic(&self.path, &self.data, "战斗断点")?;
        self.last = Some(self.data.clone());
        Ok(())
    }
    fn clear(&self) -> Result<(), String> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("清除战斗断点失败，{e}")),
        }
    }
}

impl Runner {
    pub(crate) fn attach_journal(&mut self, journal: Option<Journal>) {
        if let Some(j) = &journal {
            if j.restoring {
                let d = &j.data;
                self.statistics.baseline = d.progress.clone();
                *self.run.progress.lock().unwrap() = d.progress.clone();
                self.statistics.five_star_ce_drop_count = d.ce_count;
                self.statistics.pending_ap_recovery_item = d.pending_ap;
                self.settlement.round = d.round;
                if let Some(members) = d.members.clone() {
                    self.battle.observed_party = Some(ObservedPartyState::new(members));
                }
            }
        }
        self.journal = journal;
    }
    pub(super) fn save_resume(&mut self) {
        let Some(j) = &mut self.journal else { return };
        j.data.progress = self.run.progress_snapshot();
        j.data.pending_ap = self.statistics.pending_ap_recovery_item;
        j.data.ce_count = self.statistics.five_star_ce_drop_count;
        j.data.round = self.settlement.round;
        if j.data.round != RoundSettlement::AwaitingResult {
            j.data.cursor = None;
            j.data.members = None;
        } else {
            j.data.members = self
                .battle
                .observed_party
                .as_ref()
                .map(|p| p.members.clone());
        }
        if let Err(err) = j.persist() {
            let _ = j.clear();
            self.journal = None;
            self.emit_warn("Battle", &format!("{err}，本次继续运行但不提供断点"));
        }
    }
    pub(super) fn close_journal(&mut self) {
        if matches!(*self.run.state.lock().unwrap(), RunnerState::Finished) {
            if let Some(j) = self.journal.take() {
                if let Err(err) = j.clear() {
                    self.emit_warn("Battle", &err)
                }
            }
        } else {
            self.save_resume();
        }
    }
    pub(super) fn current_cursor(&self) -> Option<Cursor> {
        self.journal.as_ref().and_then(|j| j.data.cursor)
    }
    pub(super) fn set_phase(&mut self, phase: Phase) {
        if let Some(c) = self.journal.as_mut().and_then(|j| j.data.cursor.as_mut()) {
            c.phase = phase;
            self.save_resume();
        }
    }
    pub(super) fn action_finished(&mut self, next: usize) {
        if let Some(c) = self.journal.as_mut().and_then(|j| j.data.cursor.as_mut()) {
            c.phase = Phase::Ready;
            c.next = next;
            self.save_resume();
        }
    }
    pub(super) fn begin_preparation(&mut self) {
        if let Some(j) = &mut self.journal {
            let scene = self.battle.current_scene_index;
            let turn = self.battle.current_turn_index;
            if j.data
                .cursor
                .is_none_or(|c| (c.scene, c.turn) != (scene, turn))
            {
                j.data.cursor = Some(Cursor {
                    scene,
                    turn,
                    ..Default::default()
                });
                self.save_resume();
            }
        }
    }
    pub(super) fn restore_screen(&mut self, screen: Screen) -> AutomationResult<()> {
        let Some(j) = &mut self.journal else {
            return Ok(());
        };
        if !j.restoring || screen == Screen::Unknown {
            return Ok(());
        }
        if let Some(c) = j.data.cursor {
            if screen == Screen::Battle {
                return Ok(());
            } // verify the wave in handle_battle
            if screen == Screen::Attack && c.phase == Phase::Cards {
                self.battle.current_scene_index = c.scene;
                self.battle.current_turn_index = c.turn;
                self.battle.last_screen_scene = Some(c.scene as u32 + 1);
                self.battle.executed_turn_key = Some((c.scene, c.turn));
                self.battle.scene_config_used = true;
            } else if !proves_battle_settlement(screen) && screen != Screen::BattleResultContinue {
                return Err("画面与战斗断点不一致，请返回原战斗画面后续跑。".into());
            }
        }
        j.restoring = false;
        Ok(())
    }
    pub(super) fn restore_wave(&mut self, scene: Option<u32>) -> AutomationResult<()> {
        let Some(j) = &mut self.journal else {
            return Ok(());
        };
        if !j.restoring {
            return Ok(());
        }
        if let Some(c) = j.data.cursor {
            let Some(index) = scene.and_then(|m| m.checked_sub(1)).map(|m| m as usize) else {
                return Err("未确认断点对应的战斗场次，已保留断点".into());
            };
            let turn = c.turn_on(index)?;
            self.battle.current_scene_index = index;
            self.battle.current_turn_index = turn;
            self.battle.last_screen_scene = scene;
            if c.phase == Phase::Submitted {
                j.data.cursor = None;
                // Reconstruct lineup effects of the submitted NPs on the next turn.
                self.battle.observed_party = None;
            }
            self.emit(
                "Battle",
                &format!(
                    "断点续跑，已完成 {} 轮，Battle {} Turn {}",
                    self.run.completed_runs(),
                    index + 1,
                    turn + 1
                ),
            );
        }
        self.journal.as_mut().unwrap().restoring = false;
        Ok(())
    }
}

impl Cursor {
    fn turn_on(self, index: usize) -> Result<usize, String> {
        if self.scene == index {
            return Ok(self
                .turn
                .saturating_add(usize::from(self.phase == Phase::Submitted)));
        }
        if self.phase == Phase::Submitted && index == self.scene.saturating_add(1) {
            return Ok(0);
        }
        Err("当前场次与上次断点不符，未重放技能，请核对战斗画面。".into())
    }
}

impl BattleRunProgressEvent {
    // The UI and AP limits use cumulative progress. Each statistics row must
    // only include rounds and resources attributed to its own worker.
    pub(super) fn since(&self, prior: &Self) -> Self {
        let a = &self.ap_recovery_usage;
        let b = &prior.ap_recovery_usage;
        Self {
            completed_runs: self.completed_runs.saturating_sub(prior.completed_runs),
            max_runs: self.max_runs,
            ap_recovery_usage: BattleRunApRecoveryUsage {
                rainbow: a.rainbow.saturating_sub(b.rainbow),
                gold: a.gold.saturating_sub(b.gold),
                silver: a.silver.saturating_sub(b.silver),
                bronze: a.bronze.saturating_sub(b.bronze),
                copper: a.copper.saturating_sub(b.copper),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::projects::new_project;
    use crate::device::DeviceTarget;
    use crate::models::ProjectRepeatMode;

    #[test]
    fn restart_preserves_limits_and_cursor_without_double_counting_history() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = new_project("所长双③".into(), false, GrandClass::Saber);
        p.repeat_mode = Some(ProjectRepeatMode::Count);
        p.repeat_count = Some(10);
        p.ap_recovery_limits.bronze = Some(2);
        let dev = DeviceTarget::Adb {
            serial: Some("device_a".into()),
        };
        let journal = |p: &crate::Project, server, device: &DeviceTarget| {
            Journal::new(dir.path(), p, &[], server, device).unwrap()
        };
        let mut first = journal(&p, Server::Jp, &dev);
        assert!(first.info().unwrap().is_none());
        first.data.progress.completed_runs = 2;
        first.data.progress.max_runs = Some(10);
        first.data.progress.ap_recovery_usage.bronze = 2;
        first.data.cursor = Some(Cursor {
            scene: 1,
            turn: 0,
            next: 2,
            phase: Phase::Waiting,
        });
        first.persist().unwrap();
        let id = first.info().unwrap().unwrap().id;
        let mut second = journal(&p, Server::Jp, &dev);
        assert!(second.restore("stale").is_err());
        second.restore(&id).unwrap();
        assert_eq!(second.data.cursor, first.data.cursor);
        let original = second.data.progress.clone();
        assert_eq!(original.max_runs.unwrap() - original.completed_runs, 8);
        let items = available_ap_recovery_items(
            &[ApRecoveryItem::Bronze, ApRecoveryItem::Copper],
            p.ap_recovery_limits,
            &original.ap_recovery_usage,
        );
        assert_eq!(items, [ApRecoveryItem::Copper]);
        let mut total = original.clone();
        total.completed_runs += 1;
        total.ap_recovery_usage.copper += 1;
        let delta = total.since(&original);
        assert_eq!(
            (
                delta.completed_runs,
                delta.ap_recovery_usage.bronze,
                delta.ap_recovery_usage.copper
            ),
            (1, 0, 1)
        );
        second.persist().unwrap();
        assert!(journal(&p, Server::Jp, &dev).restore(&id).is_err());
        assert!(journal(&p, Server::Cn, &dev).info().unwrap().is_none());
        let other = DeviceTarget::Adb {
            serial: Some("device_b".into()),
        };
        assert!(journal(&p, Server::Jp, &other).info().unwrap().is_none());
        p.repeat_count = Some(9);
        assert!(journal(&p, Server::Jp, &dev).info().unwrap().is_none());
        second.data.progress.completed_runs = 10;
        second.persist().unwrap();
        assert!(second.info().unwrap().is_none());
        second.clear().unwrap();
        assert!(!second.path.exists());
    }
    #[test]
    fn require_matching_wave_and_only_advance_after_submission() {
        let mut c = Cursor {
            scene: 1,
            turn: 1,
            next: 2,
            phase: Phase::Waiting,
        };
        assert_eq!(c.turn_on(1), Ok(1));
        assert!(c.turn_on(0).is_err());
        assert!(c.turn_on(2).is_err());
        c.phase = Phase::Submitted;
        assert_eq!(c.turn_on(1), Ok(2));
        assert_eq!(c.turn_on(2), Ok(0));
        assert!(c.turn_on(0).is_err());
    }
}
