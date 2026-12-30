//! Missions & Daily Quests overlay body.
//!
//! Displays active seasonal/crucible/regular/event missions alongside Tinkerer
//! daily quests. Supports both Compact Cards (progress bars + mark chips) and
//! Ultra-Compact Icon Pills, projecting both modes from a single unified model
//! so mission counts, ordering, live unlocks/completions, and quest states
//! always stay identical across layouts.

use std::collections::{HashMap, HashSet};

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Margin, Rect, RichText, Sense, Stroke,
    StrokeKind, Vec2,
};
use realmhound_core::api::MissionState;
use realmhound_core::protocol::data::QuestData;
use realmhound_core::settings::{
    OverlayMissionFilterSource, OverlayMissionsDisplayMode, OverlayQuestFilterSource,
    OverlayQuestSide, OverlaySettings, QuestMarkProgressMode, TaskbarSettings,
};
use realmhound_core::vault::AccountData;

use crate::panels::missions::{
    completion_fraction, current_char_from, mission_eligible, mission_fallback_icon, obj_icon,
    on_cooldown, paint_obj_icon, CurrentChar, ObjIcon,
};
use crate::panels::quest::{is_daily_chest_quest, quest_section_info};
use crate::processing::{
    MissionCategory, MissionEntryView, MissionView, ObjectiveKind, ObjectiveView, RewardView,
};
use crate::rendering::SpriteRenderer;

use super::{overlay_tooltip, row_text, scrollbar_hit, HitRegions, OverlayContent};

/// Layout-mode toggle glyph verified in the bundled font stack.
pub(super) const MODE_GLYPH: &str = "\u{25A4}";

/// Read-only app inputs needed to project missions and quests for the overlay.
pub struct MissionsOverlayInput<'a> {
    pub mission_view: &'a MissionView,
    pub mission_gen: u64,
    pub hidden_missions: &'a HashSet<i64>,
    pub quests: &'a [QuestData],
    pub quests_revision: u64,
    pub hidden_quests: &'a HashSet<String>,
    pub item_counts: Option<&'a HashMap<i32, (u32, u32)>>,
    pub quest_mark_mode: QuestMarkProgressMode,
    pub taskbar_settings: &'a TaskbarSettings,
    pub quests_stale: bool,
    pub account_data: &'a AccountData,
    pub account_epoch: u64,
    pub char_epoch: (u64, u64),
    pub live_char_id: Option<i32>,
    pub is_seasonal_char: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct TaskConfigKey {
    show_missions: bool,
    missions_source: OverlayMissionFilterSource,
    show_claimable: bool,
    only_eligible: bool,
    show_mission_names: bool,
    show_mission_rewards: bool,
    show_quests: bool,
    quests_source: OverlayQuestFilterSource,
    quests_side: OverlayQuestSide,
    quests_only_with_progress: bool,
    quests_show_names: bool,
    quests_show_rewards: bool,
}

impl TaskConfigKey {
    fn from_settings(cfg: &OverlaySettings) -> Self {
        Self {
            show_missions: cfg.missions_show_missions,
            missions_source: cfg.missions_source,
            show_claimable: cfg.missions_show_claimable,
            only_eligible: cfg.missions_only_eligible,
            show_mission_names: cfg.missions_show_names,
            show_mission_rewards: cfg.missions_show_rewards,
            show_quests: cfg.missions_show_quests,
            quests_source: cfg.quests_source,
            quests_side: cfg.quests_side,
            quests_only_with_progress: cfg.quests_only_with_progress,
            quests_show_names: cfg.quests_show_names,
            quests_show_rewards: cfg.quests_show_rewards,
        }
    }
}

struct ProjectionCacheKey {
    mission_gen: u64,
    account_epoch: u64,
    char_epoch: (u64, u64),
    quests_revision: u64,
    live_char_id: Option<i32>,
    is_seasonal_char: bool,
    quests_stale: bool,
    mark_mode: QuestMarkProgressMode,
    hidden_missions: HashSet<i64>,
    taskbar: TaskbarSettings,
    task_cfg: TaskConfigKey,
}

#[derive(Clone)]
struct OverlayObjectiveBar {
    icon: ObjIcon,
    label: String,
    pill_prefix: String,
    pill_qualifier: String,
    have: i32,
    need: i32,
    remaining: i32,
}

#[derive(Clone, Debug)]
struct OverlayRewardChip {
    object_id: i32,
    amount: i64,
}

#[derive(Clone)]
struct OverlayMissionCard {
    uid: i64,
    name: String,
    desc: String,
    category: MissionCategory,
    state: MissionState,
    one_of: bool,
    eligible: bool,
    fraction: f32,
    fallback_icon: ObjIcon,
    objectives: Vec<OverlayObjectiveBar>,
    bxp: i64,
    item_rewards: Vec<OverlayRewardChip>,
}

impl OverlayMissionCard {
    fn is_claimable(&self) -> bool {
        self.state == MissionState::Claimable
    }

    fn short_cat(&self) -> &'static str {
        match self.category {
            MissionCategory::Regular => "REG",
            MissionCategory::Seasonal => "SSN",
            MissionCategory::Crucible => "CRU",
            MissionCategory::Event => "EVT",
        }
    }

    fn display_title(&self) -> &str {
        if !self.name.trim().is_empty() {
            self.name.trim()
        } else {
            self.desc.trim()
        }
    }

    /// Objectives to surface in Ultra-Compact Pills mode.
    ///
    /// OR (`one_of`) missions always keep every option visible so no choice is
    /// hidden; AND missions surface every still-incomplete condition so
    /// completed prerequisites drop away as the player clears them.
    fn pill_objectives(&self) -> Vec<&OverlayObjectiveBar> {
        if self.one_of {
            self.objectives.iter().collect()
        } else {
            let inc: Vec<&OverlayObjectiveBar> =
                self.objectives.iter().filter(|o| o.remaining > 0).collect();
            if inc.is_empty() {
                self.objectives.iter().collect()
            } else {
                inc
            }
        }
    }

    fn tooltip_text(&self) -> String {
        let mut lines = Vec::new();
        let status = if self.is_claimable() {
            " — Ready to claim"
        } else if !self.eligible {
            " — Ineligible on current character"
        } else {
            ""
        };
        lines.push(format!(
            "[{}] {}{}",
            self.short_cat(),
            self.display_title(),
            status
        ));
        let joiner = if self.one_of { "OR " } else { "& " };
        for (idx, obj) in self.objectives.iter().enumerate() {
            let lead = if self.objectives.len() > 1 && (self.one_of || idx > 0) {
                joiner
            } else {
                ""
            };
            lines.push(format!(
                "  {}{}: {}/{}",
                lead, obj.label, obj.have, obj.need
            ));
        }
        if self.bxp > 0 {
            lines.push(format!("  Reward: {}", format_bxp_compact(self.bxp)));
        }
        lines.join("\n")
    }
}

#[derive(Clone, Debug)]
struct OverlayQuestMark {
    item_id: i32,
    need: u32,
    seasonal_have: u32,
    regular_have: u32,
}

impl OverlayQuestMark {
    fn remaining_primary(&self, primary_seasonal: bool) -> u32 {
        let have = if primary_seasonal {
            self.seasonal_have
        } else {
            self.regular_have
        };
        self.need.saturating_sub(have)
    }

    fn met(&self, primary_seasonal: bool, show_both_sides: bool) -> bool {
        if show_both_sides {
            self.seasonal_have >= self.need && self.regular_have >= self.need
        } else if primary_seasonal {
            self.seasonal_have >= self.need
        } else {
            self.regular_have >= self.need
        }
    }
}

#[derive(Clone, Debug)]
struct OverlayQuestRow {
    id: String,
    name: String,
    reward_item_id: Option<i32>,
    marks: Vec<OverlayQuestMark>,
    seasonal_completable: bool,
    regular_completable: bool,
    total_have_primary: u32,
    total_need: u32,
}

impl OverlayQuestRow {
    fn completable(&self, primary_seasonal: bool, show_both_sides: bool) -> bool {
        if show_both_sides {
            self.seasonal_completable || self.regular_completable
        } else if primary_seasonal {
            self.seasonal_completable
        } else {
            self.regular_completable
        }
    }

    fn display_name(&self) -> &str {
        let trimmed = self.name.trim();
        if trimmed.is_empty() {
            "Daily Quest"
        } else {
            trimmed
        }
    }

    fn tooltip_text(
        &self,
        primary_seasonal: bool,
        show_both_sides: bool,
        quests_stale: bool,
    ) -> String {
        let mut lines = Vec::new();
        let status = if quests_stale {
            " (Stale — visit Tinkerer)"
        } else if self.completable(primary_seasonal, show_both_sides) {
            " — Ready to turn in"
        } else {
            ""
        };
        lines.push(format!("{}{}", self.display_name(), status));
        for m in &self.marks {
            if show_both_sides {
                lines.push(format!(
                    "  Seasonal {}/{} | Regular {}/{}",
                    m.seasonal_have.min(m.need),
                    m.need,
                    m.regular_have.min(m.need),
                    m.need
                ));
            } else {
                let have = if primary_seasonal {
                    m.seasonal_have
                } else {
                    m.regular_have
                };
                lines.push(format!("  Marks: {}/{}", have.min(m.need), m.need));
            }
        }
        lines.join("\n")
    }
}

#[derive(Clone, Default)]
struct ProjectedData {
    missions: Vec<OverlayMissionCard>,
    quests: Vec<OverlayQuestRow>,
    primary_seasonal: bool,
    show_both_quest_sides: bool,
    quests_stale: bool,
    defs_loaded: bool,
}

#[derive(Default)]
pub(super) struct MissionsOverlay {
    cache_key: Option<ProjectionCacheKey>,
    projected: ProjectedData,
}

impl MissionsOverlay {
    pub(super) fn is_initialized(&self) -> bool {
        self.cache_key.is_some()
    }

    pub(super) fn refresh(&mut self, cfg: &OverlaySettings, input: &MissionsOverlayInput<'_>) {
        let task_cfg = TaskConfigKey::from_settings(cfg);
        let needs_reproject = self.cache_key.as_ref().is_none_or(|k| {
            k.mission_gen != input.mission_gen
                || k.account_epoch != input.account_epoch
                || k.char_epoch != input.char_epoch
                || k.quests_revision != input.quests_revision
                || k.live_char_id != input.live_char_id
                || k.is_seasonal_char != input.is_seasonal_char
                || k.quests_stale != input.quests_stale
                || k.mark_mode != input.quest_mark_mode
                || &k.hidden_missions != input.hidden_missions
                || &k.taskbar != input.taskbar_settings
                || k.task_cfg != task_cfg
        });
        if !needs_reproject {
            return;
        }
        self.projected = project_overlay_data(cfg, input);
        self.cache_key = Some(ProjectionCacheKey {
            mission_gen: input.mission_gen,
            account_epoch: input.account_epoch,
            char_epoch: input.char_epoch,
            quests_revision: input.quests_revision,
            live_char_id: input.live_char_id,
            is_seasonal_char: input.is_seasonal_char,
            quests_stale: input.quests_stale,
            mark_mode: input.quest_mark_mode,
            hidden_missions: input.hidden_missions.clone(),
            taskbar: input.taskbar_settings.clone(),
            task_cfg,
        });
    }
}

pub(super) struct MissionsContent<'a> {
    pub overlay: &'a mut MissionsOverlay,
    pub cfg: &'a mut OverlaySettings,
}

impl OverlayContent for MissionsContent<'_> {
    fn title_extras(&mut self, ui: &mut egui::Ui) {
        let is_pills =
            self.cfg.missions_display_mode == OverlayMissionsDisplayMode::UltraCompactPills;
        let color = if is_pills {
            Color32::from_rgb(120, 160, 230)
        } else {
            Color32::from_gray(150)
        };
        let tip = if is_pills {
            "Switch to compact cards with progress bars"
        } else {
            "Switch to ultra-compact icon pills"
        };
        let response = ui.add(
            egui::Button::new(RichText::new(MODE_GLYPH).size(11.0).color(color))
                .frame(false)
                .min_size(egui::vec2(16.0, 0.0)),
        );
        overlay_tooltip(ui, &response, tip);
        if response.clicked() {
            self.cfg.missions_display_mode = if is_pills {
                OverlayMissionsDisplayMode::CompactCards
            } else {
                OverlayMissionsDisplayMode::UltraCompactPills
            };
        }
    }

    fn body(&mut self, ui: &mut egui::Ui, sprites: &mut SpriteRenderer, hits: &mut HitRegions) {
        let projected = &self.overlay.projected;
        let cfg = &*self.cfg;
        let card_bg = Color32::from_rgba_unmultiplied(28, 32, 42, 175);

        let output = super::scroll_rows(ui, "overlay_missions_scroll", |ui| {
            match cfg.missions_display_mode {
                OverlayMissionsDisplayMode::CompactCards => {
                    render_compact_cards_body(ui, sprites, cfg, projected, card_bg);
                }
                OverlayMissionsDisplayMode::UltraCompactPills => {
                    render_ultra_compact_pills_body(ui, sprites, cfg, projected, card_bg);
                }
            }
        });
        if let Some(bar) = scrollbar_hit(&output) {
            hits.add(bar);
        }
    }
}

fn is_entry_claimable(e: &MissionEntryView) -> bool {
    matches!(e.state, MissionState::Claimable)
        || (e.complete && !matches!(e.state, MissionState::Claimed | MissionState::Locked))
}

fn pill_prefix_for(o: &ObjectiveView) -> String {
    if matches!(o.kind, ObjectiveKind::Difficulty) {
        o.target.trim().to_string()
    } else {
        String::new()
    }
}

fn pill_qualifier_for(o: &ObjectiveView) -> String {
    match o.target.trim() {
        "VETERAN_ENCOUNTER" => "Vet".to_string(),
        "ADEPT_ENCOUNTER" => "Adept".to_string(),
        "GOD" => "Gods".to_string(),
        _ => String::new(),
    }
}

fn project_overlay_data(cfg: &OverlaySettings, input: &MissionsOverlayInput<'_>) -> ProjectedData {
    let current_char: Option<CurrentChar> =
        current_char_from(input.account_data, input.live_char_id);

    let (primary_seasonal, show_both_quest_sides) = match cfg.quests_side {
        OverlayQuestSide::FollowApp => match input.quest_mark_mode {
            QuestMarkProgressMode::Seasonal => (true, false),
            QuestMarkProgressMode::Regular => (false, false),
            QuestMarkProgressMode::Both => (input.is_seasonal_char, true),
        },
        OverlayQuestSide::Seasonal => (true, false),
        OverlayQuestSide::Regular => (false, false),
        OverlayQuestSide::Both => (input.is_seasonal_char, true),
    };

    let missions = if cfg.missions_show_missions {
        project_missions(cfg, input, current_char)
    } else {
        Vec::new()
    };

    let empty_counts = HashMap::new();
    let counts = input.item_counts.unwrap_or(&empty_counts);
    let quests = if cfg.missions_show_quests {
        project_quests(cfg, input, counts, primary_seasonal, show_both_quest_sides)
    } else {
        Vec::new()
    };

    ProjectedData {
        missions,
        quests,
        primary_seasonal,
        show_both_quest_sides,
        quests_stale: input.quests_stale,
        defs_loaded: input.mission_view.defs_loaded,
    }
}

fn project_missions(
    cfg: &OverlaySettings,
    input: &MissionsOverlayInput<'_>,
    current_char: Option<CurrentChar>,
) -> Vec<OverlayMissionCard> {
    let entries = &input.mission_view.entries;
    // Claimable and on-cooldown missions do not count as active tracked work, so
    // TrackedOrActive falls back to active unlocked missions once tracked ones finish.
    let any_tracked = entries.iter().any(|e| {
        let uid = e.uid();
        !is_entry_claimable(e)
            && !on_cooldown(e)
            && e.state == MissionState::InProgress
            && input.taskbar_settings.mission_tracked(uid)
            && !input.hidden_missions.contains(&uid)
    });

    let mut cards = Vec::new();
    for e in entries {
        if !e.defs_loaded {
            continue;
        }
        let uid = e.uid();
        if input.hidden_missions.contains(&uid) || on_cooldown(e) {
            continue;
        }

        let claimable = is_entry_claimable(e);
        let eff_state = if claimable {
            MissionState::Claimable
        } else {
            e.state
        };

        match cfg.missions_source {
            OverlayMissionFilterSource::AllInProgress => {}
            OverlayMissionFilterSource::TrackedOnly => {
                if !input.taskbar_settings.mission_tracked(uid) {
                    continue;
                }
            }
            OverlayMissionFilterSource::TrackedOrActive => {
                if any_tracked && !input.taskbar_settings.mission_tracked(uid) && !claimable {
                    continue;
                }
            }
        }

        match eff_state {
            MissionState::InProgress => {}
            MissionState::Claimable => {
                if !cfg.missions_show_claimable {
                    continue;
                }
            }
            MissionState::Locked | MissionState::Claimed | MissionState::Unknown(_) => continue,
        }

        let eligible = mission_eligible(current_char, e.participants, &e.worn_restriction);
        if cfg.missions_only_eligible && current_char.is_some() && !eligible {
            continue;
        }

        let fallback = mission_fallback_icon(e);
        let objectives: Vec<OverlayObjectiveBar> = e
            .objectives
            .iter()
            .filter(|o| o.need > 0)
            .map(|o| {
                let have = o.have.clamp(0, o.need);
                OverlayObjectiveBar {
                    icon: obj_icon(o, &fallback),
                    label: short_objective_label(o, &e.desc),
                    pill_prefix: pill_prefix_for(o),
                    pill_qualifier: pill_qualifier_for(o),
                    have,
                    need: o.need,
                    remaining: (o.need - have).max(0),
                }
            })
            .collect();

        if objectives.is_empty() && eff_state != MissionState::Claimable {
            continue;
        }

        let mut bxp = 0i64;
        let mut item_rewards = Vec::new();
        for r in &e.rewards_detail {
            match r {
                RewardView::Bxp(amount) => bxp += *amount,
                RewardView::Item {
                    object_id, amount, ..
                } if *object_id > 0 => {
                    item_rewards.push(OverlayRewardChip {
                        object_id: *object_id,
                        amount: *amount,
                    });
                }
                _ => {}
            }
        }

        cards.push(OverlayMissionCard {
            uid,
            name: e.name.clone(),
            desc: e.desc.clone(),
            category: e.category,
            state: eff_state,
            one_of: e.one_of,
            eligible,
            fraction: completion_fraction(e),
            fallback_icon: fallback,
            objectives,
            bxp,
            item_rewards,
        });
    }

    cards.sort_by(|a, b| {
        let a_claim = a.is_claimable();
        let b_claim = b.is_claimable();
        b_claim
            .cmp(&a_claim)
            .then_with(|| b.eligible.cmp(&a.eligible))
            .then_with(|| b.fraction.total_cmp(&a.fraction))
            .then_with(|| a.category.order().cmp(&b.category.order()))
            .then_with(|| a.uid.cmp(&b.uid))
    });

    cards
}

fn short_objective_label(o: &ObjectiveView, mission_desc: &str) -> String {
    if let Some(d) = &o.dungeon_name {
        if !d.is_empty() {
            return d.clone();
        }
    }
    if matches!(o.kind, ObjectiveKind::Difficulty) && !o.target.trim().is_empty() {
        return format!("Diff {}", o.target.trim());
    }
    if !o.label.trim().is_empty() {
        return o.label.trim().to_string();
    }
    mission_desc.trim().to_string()
}

fn project_quests(
    cfg: &OverlaySettings,
    input: &MissionsOverlayInput<'_>,
    counts: &HashMap<i32, (u32, u32)>,
    primary_seasonal: bool,
    show_both_sides: bool,
) -> Vec<OverlayQuestRow> {
    let any_tracked_chest = input.quests.iter().any(|q| {
        is_daily_chest_quest(q)
            && !input.hidden_quests.contains(&q.id)
            && input.taskbar_settings.quest_tracked(&q.id)
    });

    let mut rows = Vec::new();
    for q in input.quests {
        if input.hidden_quests.contains(&q.id) {
            continue;
        }
        let is_chest = is_daily_chest_quest(q);
        let (section_title, is_daily) = quest_section_info(q);

        let keep = match cfg.quests_source {
            OverlayQuestFilterSource::TrackedChestsOnly => {
                is_chest && input.taskbar_settings.quest_tracked(&q.id)
            }
            OverlayQuestFilterSource::TrackedOrAllChests => {
                if any_tracked_chest {
                    is_chest && input.taskbar_settings.quest_tracked(&q.id)
                } else {
                    is_chest
                }
            }
            OverlayQuestFilterSource::AllDailyChests => is_chest,
            OverlayQuestFilterSource::AllDailyQuests => {
                is_daily || is_chest || matches!(section_title, "Event Tinkerer" | "Other")
            }
        };
        if !keep {
            continue;
        }

        let mut mark_order: Vec<(i32, u32)> = Vec::new();
        for &req_id in &q.requirements {
            if let Some(entry) = mark_order.iter_mut().find(|(id, _)| *id == req_id) {
                entry.1 += 1;
            } else {
                mark_order.push((req_id, 1));
            }
        }
        if mark_order.is_empty() {
            continue;
        }

        let mut marks = Vec::with_capacity(mark_order.len());
        let mut seasonal_completable = true;
        let mut regular_completable = true;
        let mut total_have_s = 0u32;
        let mut total_have_r = 0u32;
        let mut total_need = 0u32;

        for (item_id, need) in mark_order {
            let (s_owned, r_owned) = counts.get(&item_id).copied().unwrap_or((0, 0));
            if s_owned < need {
                seasonal_completable = false;
            }
            if r_owned < need {
                regular_completable = false;
            }
            total_have_s += s_owned.min(need);
            total_have_r += r_owned.min(need);
            total_need += need;
            marks.push(OverlayQuestMark {
                item_id,
                need,
                seasonal_have: s_owned,
                regular_have: r_owned,
            });
        }

        let total_have_primary = if show_both_sides {
            total_have_s.max(total_have_r)
        } else if primary_seasonal {
            total_have_s
        } else {
            total_have_r
        };

        if cfg.quests_only_with_progress && total_have_primary == 0 {
            continue;
        }

        rows.push(OverlayQuestRow {
            id: q.id.clone(),
            name: q.name.clone(),
            reward_item_id: q.rewards.first().copied(),
            marks,
            seasonal_completable,
            regular_completable,
            total_have_primary,
            total_need: total_need.max(1),
        });
    }

    rows.sort_by(|a, b| {
        let a_ready = a.completable(primary_seasonal, show_both_sides);
        let b_ready = b.completable(primary_seasonal, show_both_sides);
        let fa = a.total_have_primary as f32 / a.total_need as f32;
        let fb = b.total_have_primary as f32 / b.total_need as f32;
        b_ready.cmp(&a_ready).then_with(|| fb.total_cmp(&fa))
    });

    rows
}

fn format_bxp_compact(bxp: i64) -> String {
    if bxp >= 1_000_000 {
        let m = bxp as f64 / 1_000_000.0;
        if (m - m.round()).abs() < 0.05 {
            format!("{}M BXP", m.round() as i64)
        } else {
            format!("{m:.1}M BXP")
        }
    } else if bxp >= 1_000 {
        let k = bxp as f64 / 1_000.0;
        if (k - k.round()).abs() < 0.05 {
            format!("{}K BXP", k.round() as i64)
        } else {
            format!("{k:.1}K BXP")
        }
    } else {
        format!("{bxp} BXP")
    }
}

fn empty_state_hint(cfg: &OverlaySettings, projected: &ProjectedData) -> &'static str {
    if !projected.defs_loaded && cfg.missions_show_missions {
        "No missions/quests loaded yet — press Refresh or visit the Tinkerer"
    } else {
        "No matching missions or daily quests"
    }
}

fn render_compact_cards_body(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    cfg: &OverlaySettings,
    projected: &ProjectedData,
    card_bg: Color32,
) {
    let show_m = cfg.missions_show_missions && !projected.missions.is_empty();
    let show_q = cfg.missions_show_quests && !projected.quests.is_empty();

    if !show_m && !show_q {
        ui.label(row_text(
            empty_state_hint(cfg, projected),
            Color32::from_gray(125),
        ));
        return;
    }

    if show_m {
        render_section_title(ui, "MISSIONS", projected.missions.len(), false);
        for (i, card) in projected.missions.iter().enumerate() {
            if i > 0 {
                ui.add_space(3.0);
            }
            render_single_mission_card(ui, sprite_renderer, cfg, card, card_bg);
        }
    }

    if show_m && show_q {
        ui.add_space(5.0);
    }

    if show_q {
        render_section_title(
            ui,
            "DAILY QUESTS",
            projected.quests.len(),
            projected.quests_stale,
        );
        for (i, qrow) in projected.quests.iter().enumerate() {
            if i > 0 {
                ui.add_space(3.0);
            }
            render_single_quest_row(
                ui,
                sprite_renderer,
                cfg,
                qrow,
                projected.primary_seasonal,
                projected.show_both_quest_sides,
                projected.quests_stale,
                card_bg,
            );
        }
    }
}

fn elide_text_to_width(
    ui: &egui::Ui,
    text: &str,
    font: &FontId,
    color: Color32,
    max_w: f32,
) -> std::sync::Arc<egui::Galley> {
    let full = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), color);
    if full.size().x <= max_w {
        return full;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    let mut best = ui
        .painter()
        .layout_no_wrap("\u{2026}".to_string(), font.clone(), color);
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let candidate: String = chars[..mid].iter().collect::<String>() + "\u{2026}";
        let galley = ui.painter().layout_no_wrap(candidate, font.clone(), color);
        if galley.size().x <= max_w {
            best = galley;
            lo = mid + 1;
        } else {
            if mid == 0 {
                break;
            }
            hi = mid - 1;
        }
    }
    best
}

fn render_single_mission_card(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    cfg: &OverlaySettings,
    card: &OverlayMissionCard,
    card_bg: Color32,
) {
    let (cr, cg, cb) = card.category.color();
    let cat_color = Color32::from_rgb(cr, cg, cb);
    let is_claimable = card.is_claimable();

    let border_c = if is_claimable {
        Color32::from_rgba_unmultiplied(245, 200, 65, 185)
    } else {
        Color32::from_rgba_unmultiplied(cr, cg, cb, 75)
    };

    let card_resp = egui::Frame::NONE
        .fill(card_bg)
        .stroke(Stroke::new(1.0_f32, border_c))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin {
            left: 7,
            right: 5,
            top: 3,
            bottom: 3,
        })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if !card.eligible {
                ui.multiply_opacity(0.60);
            }

            if cfg.missions_show_names || cfg.missions_show_rewards || is_claimable {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    egui::Frame::NONE
                        .fill(Color32::from_rgba_unmultiplied(cr, cg, cb, 40))
                        .corner_radius(CornerRadius::same(2))
                        .inner_margin(Margin::symmetric(3, 0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(card.short_cat())
                                    .size(8.5)
                                    .strong()
                                    .color(cat_color),
                            );
                        });

                    if cfg.missions_show_names {
                        ui.add(
                            egui::Label::new(
                                RichText::new(card.display_title())
                                    .size(10.5)
                                    .strong()
                                    .color(Color32::from_rgb(235, 240, 248)),
                            )
                            .truncate(),
                        );
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        if is_claimable {
                            egui::Frame::NONE
                                .fill(Color32::from_rgba_unmultiplied(240, 190, 40, 55))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(245, 200, 65)))
                                .corner_radius(CornerRadius::same(2))
                                .inner_margin(Margin::symmetric(3, 0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("CLAIM")
                                            .size(8.5)
                                            .strong()
                                            .color(Color32::from_rgb(255, 220, 90)),
                                    );
                                });
                        } else if cfg.missions_show_rewards {
                            for chip in card.item_rewards.iter().rev() {
                                if chip.amount > 1 {
                                    ui.label(
                                        RichText::new(format!("x{}", chip.amount))
                                            .size(9.0)
                                            .color(Color32::from_rgb(210, 215, 225)),
                                    );
                                }
                                let (r_rect, _) =
                                    ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
                                sprite_renderer.draw_outlined_sprite_in_rect_fit_tinted(
                                    ui,
                                    chip.object_id,
                                    r_rect,
                                    Color32::WHITE,
                                );
                            }
                            if card.bxp > 0 {
                                ui.label(
                                    RichText::new(format_bxp_compact(card.bxp))
                                        .size(9.0)
                                        .strong()
                                        .color(Color32::from_rgb(75, 225, 145)),
                                );
                            }
                        }
                    });
                });
                ui.add_space(2.0);
            }

            let multi = card.objectives.len() > 1;
            for (idx, obj) in card.objectives.iter().enumerate() {
                if idx > 0 {
                    ui.add_space(2.0);
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    let (icon_rect, _) =
                        ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
                    paint_icon_with_fallback(
                        ui,
                        sprite_renderer,
                        &obj.icon,
                        &card.fallback_icon,
                        icon_rect,
                    );

                    let avail_w = ui.available_width().max(50.0);
                    let bar_h = 13.5;
                    let (bar_rect, _) =
                        ui.allocate_exact_size(egui::vec2(avail_w, bar_h), Sense::hover());

                    let frac = if obj.need > 0 {
                        (obj.have as f32 / obj.need as f32).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let done = obj.have >= obj.need && obj.need > 0;

                    let track_bg = Color32::from_rgba_unmultiplied(10, 13, 20, 190);
                    let fill_c = if done || is_claimable {
                        Color32::from_rgba_unmultiplied(215, 165, 35, 205)
                    } else {
                        Color32::from_rgba_unmultiplied(45, 125, 210, 195)
                    };

                    ui.painter()
                        .rect_filled(bar_rect, CornerRadius::same(2), track_bg);
                    if frac > 0.0 {
                        let fill_w = (bar_rect.width() * frac).max(3.0);
                        let fill_rect = Rect::from_min_size(
                            bar_rect.min,
                            egui::vec2(fill_w, bar_rect.height()),
                        );
                        ui.painter()
                            .rect_filled(fill_rect, CornerRadius::same(2), fill_c);
                    }
                    ui.painter().rect_stroke(
                        bar_rect,
                        CornerRadius::same(2),
                        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(90, 115, 145, 85)),
                        StrokeKind::Inside,
                    );

                    let count_text = format!("{}/{}", obj.have, obj.need);
                    let font = FontId::proportional(9.5);
                    let count_galley = ui.painter().layout_no_wrap(
                        count_text,
                        font.clone(),
                        Color32::from_rgb(245, 248, 255),
                    );
                    let count_pos = egui::pos2(
                        bar_rect.right() - count_galley.size().x - 4.0,
                        bar_rect.center().y - count_galley.size().y * 0.5,
                    );

                    let max_lbl_w = (count_pos.x - bar_rect.left() - 6.0).max(16.0);
                    let prefix = if multi && card.one_of {
                        "OR: "
                    } else if multi && idx > 0 {
                        "& "
                    } else {
                        ""
                    };
                    let lbl_str = format!("{prefix}{}", obj.label);
                    let lbl_galley = elide_text_to_width(
                        ui,
                        &lbl_str,
                        &font,
                        Color32::from_rgb(225, 232, 242),
                        max_lbl_w,
                    );
                    ui.painter().galley(
                        egui::pos2(
                            bar_rect.left() + 4.0,
                            bar_rect.center().y - lbl_galley.size().y * 0.5,
                        ),
                        lbl_galley,
                        Color32::WHITE,
                    );
                    ui.painter().galley(count_pos, count_galley, Color32::WHITE);
                });
            }
        });

    overlay_tooltip(ui, &card_resp.response, &card.tooltip_text());

    let r = card_resp.response.rect;
    let stripe = Rect::from_min_max(
        egui::pos2(r.left() + 1.0, r.top() + 2.0),
        egui::pos2(r.left() + 3.5, r.bottom() - 2.0),
    );
    ui.painter()
        .rect_filled(stripe, CornerRadius::same(1), cat_color);
}

#[allow(clippy::too_many_arguments)]
fn render_single_quest_row(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    cfg: &OverlaySettings,
    qrow: &OverlayQuestRow,
    primary_seasonal: bool,
    show_both_sides: bool,
    quests_stale: bool,
    card_bg: Color32,
) {
    let completable = qrow.completable(primary_seasonal, show_both_sides);
    let highlight_ready = completable && !quests_stale;

    let border_c = if highlight_ready {
        Color32::from_rgba_unmultiplied(70, 225, 145, 175)
    } else if quests_stale {
        Color32::from_rgba_unmultiplied(215, 85, 70, 120)
    } else {
        Color32::from_rgba_unmultiplied(90, 110, 140, 75)
    };

    let resp = egui::Frame::NONE
        .fill(card_bg)
        .stroke(Stroke::new(1.0_f32, border_c))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(5, 3))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if quests_stale {
                ui.multiply_opacity(0.65);
            }

            if cfg.quests_show_names || highlight_ready {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    if cfg.quests_show_rewards {
                        if let Some(rew_id) = qrow.reward_item_id {
                            let (rect, _) =
                                ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
                            sprite_renderer.draw_outlined_sprite_in_rect_fit_tinted(
                                ui,
                                rew_id,
                                rect,
                                Color32::WHITE,
                            );
                        }
                    }

                    if cfg.quests_show_names {
                        ui.add(
                            egui::Label::new(
                                RichText::new(qrow.display_name())
                                    .size(10.0)
                                    .strong()
                                    .color(Color32::from_rgb(232, 238, 246)),
                            )
                            .truncate(),
                        );
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if highlight_ready {
                            egui::Frame::NONE
                                .fill(Color32::from_rgba_unmultiplied(35, 185, 110, 55))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(70, 225, 145)))
                                .corner_radius(CornerRadius::same(2))
                                .inner_margin(Margin::symmetric(3, 0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("READY")
                                            .size(8.5)
                                            .strong()
                                            .color(Color32::from_rgb(100, 245, 165)),
                                    );
                                });
                        }
                    });
                });
                ui.add_space(1.5);
            }

            let lead_reward = (!cfg.quests_show_names && cfg.quests_show_rewards)
                .then_some(qrow.reward_item_id)
                .flatten();
            let lead = usize::from(lead_reward.is_some());
            wrapped_flow(
                ui,
                ("overlay_quest_marks", &qrow.id),
                lead + qrow.marks.len(),
                egui::vec2(4.0, 2.0),
                |ui, i, _| {
                    if let (Some(rew_id), 0) = (lead_reward, i) {
                        return ui
                            .horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                let (rect, _) =
                                    ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
                                sprite_renderer.draw_outlined_sprite_in_rect_fit_tinted(
                                    ui,
                                    rew_id,
                                    rect,
                                    Color32::WHITE,
                                );
                                ui.label(
                                    RichText::new("\u{2190}")
                                        .size(9.5)
                                        .color(Color32::from_rgb(150, 160, 175)),
                                );
                            })
                            .response
                            .rect;
                    }
                    render_quest_mark_chip(
                        ui,
                        sprite_renderer,
                        &qrow.marks[i - lead],
                        primary_seasonal,
                        show_both_sides,
                    )
                },
            );
        });

    overlay_tooltip(
        ui,
        &resp.response,
        &qrow.tooltip_text(primary_seasonal, show_both_sides, quests_stale),
    );
}

fn render_quest_mark_chip(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    m: &OverlayQuestMark,
    primary_seasonal: bool,
    show_both_sides: bool,
) -> Rect {
    let have_primary = if primary_seasonal {
        m.seasonal_have
    } else {
        m.regular_have
    };
    let met = if show_both_sides {
        m.seasonal_have >= m.need || m.regular_have >= m.need
    } else {
        have_primary >= m.need
    };

    let chip_bg = if met {
        Color32::from_rgba_unmultiplied(30, 85, 55, 160)
    } else {
        Color32::from_rgba_unmultiplied(14, 18, 26, 175)
    };
    let chip_border = if met {
        Color32::from_rgba_unmultiplied(70, 215, 135, 150)
    } else {
        Color32::from_rgba_unmultiplied(75, 95, 120, 85)
    };

    egui::Frame::NONE
        .fill(chip_bg)
        .stroke(Stroke::new(1.0_f32, chip_border))
        .corner_radius(CornerRadius::same(3))
        .inner_margin(Margin::symmetric(3, 1))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.5;
                let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
                sprite_renderer.draw_outlined_sprite_in_rect_fit_tinted(
                    ui,
                    m.item_id,
                    rect,
                    Color32::WHITE,
                );

                if show_both_sides {
                    let s_col = if m.seasonal_have >= m.need {
                        Color32::from_rgb(80, 240, 160)
                    } else {
                        Color32::from_rgb(80, 215, 195)
                    };
                    let r_col = if m.regular_have >= m.need {
                        Color32::from_rgb(80, 240, 160)
                    } else {
                        Color32::from_rgb(235, 200, 85)
                    };
                    ui.label(
                        RichText::new(format!("S:{}/{}", m.seasonal_have.min(m.need), m.need))
                            .size(9.0)
                            .strong()
                            .color(s_col),
                    );
                    ui.label(
                        RichText::new(format!("R:{}/{}", m.regular_have.min(m.need), m.need))
                            .size(9.0)
                            .strong()
                            .color(r_col),
                    );
                } else {
                    let txt_col = if met {
                        Color32::from_rgb(95, 245, 165)
                    } else if have_primary > 0 {
                        Color32::from_rgb(240, 210, 95)
                    } else {
                        Color32::from_rgb(200, 210, 225)
                    };
                    ui.label(
                        RichText::new(format!("{}/{}", have_primary.min(m.need), m.need))
                            .size(9.5)
                            .strong()
                            .color(txt_col),
                    );
                }
            });
        })
        .response
        .rect
}

/// Flow-wrap variable-width items across rows up to the container's full width,
/// passing `max_w` into each item so wide multi-condition pills can also wrap
/// their internal segments without clipping against the viewport edge.
fn wrapped_flow(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    count: usize,
    gap: Vec2,
    mut render_item: impl FnMut(&mut egui::Ui, usize, f32) -> Rect,
) {
    if count == 0 {
        return;
    }
    let base_id = ui.id().with(id_salt);
    let max_w = ui.available_width().max(1.0);
    let widths: Vec<Option<f32>> = (0..count)
        .map(|i| ui.ctx().data(|d| d.get_temp::<f32>(base_id.with(i))))
        .collect();
    let mut needs_repaint = widths.iter().any(Option::is_none);

    let fallback_w = 48.0;
    let mut rows: Vec<std::ops::Range<usize>> = Vec::new();
    let mut row_start = 0;
    let mut row_w = 0.0;
    for (i, w) in widths.iter().enumerate() {
        let w = w.unwrap_or(fallback_w);
        if i > row_start && row_w + gap.x + w > max_w {
            rows.push(row_start..i);
            row_start = i;
            row_w = w;
        } else if i == row_start {
            row_w = w;
        } else {
            row_w += gap.x + w;
        }
    }
    rows.push(row_start..count);

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = gap.y;
        for row in rows {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap.x;
                for i in row {
                    let w = render_item(ui, i, max_w).width();
                    if widths[i].is_none_or(|old| (old - w).abs() > 0.5) {
                        ui.ctx().data_mut(|d| d.insert_temp(base_id.with(i), w));
                        needs_repaint = true;
                    }
                }
            });
        }
    });

    if needs_repaint {
        ui.ctx().request_repaint();
    }
}

/// Flow-wrap segments *inside* a single pill when the mission/quest has too
/// many conditions to fit on one line of the overlay window. When everything
/// fits in `max_inner_w`, renders a single tight `horizontal` row.
fn wrapped_pill_segments(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    count: usize,
    max_inner_w: f32,
    mut render_seg: impl FnMut(&mut egui::Ui, usize) -> Rect,
) {
    if count == 0 {
        return;
    }
    let gap = egui::vec2(3.0, 2.0);
    let base_id = ui.id().with(id_salt);
    let widths: Vec<Option<f32>> = (0..count)
        .map(|i| ui.ctx().data(|d| d.get_temp::<f32>(base_id.with(i))))
        .collect();
    let mut needs_repaint = widths.iter().any(Option::is_none);

    let fallback_w = 42.0;
    let mut rows: Vec<std::ops::Range<usize>> = Vec::new();
    let mut row_start = 0;
    let mut row_w = 0.0;
    for (i, w) in widths.iter().enumerate() {
        let w = w.unwrap_or(fallback_w);
        if i > row_start && row_w + gap.x + w > max_inner_w {
            rows.push(row_start..i);
            row_start = i;
            row_w = w;
        } else if i == row_start {
            row_w = w;
        } else {
            row_w += gap.x + w;
        }
    }
    rows.push(row_start..count);

    if rows.len() <= 1 {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap.x;
            for i in 0..count {
                let w = render_seg(ui, i).width();
                if widths[i].is_none_or(|old| (old - w).abs() > 0.5) {
                    ui.ctx().data_mut(|d| d.insert_temp(base_id.with(i), w));
                    needs_repaint = true;
                }
            }
        });
    } else {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = gap.y;
            for row in rows {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap.x;
                    for i in row {
                        let w = render_seg(ui, i).width();
                        if widths[i].is_none_or(|old| (old - w).abs() > 0.5) {
                            ui.ctx().data_mut(|d| d.insert_temp(base_id.with(i), w));
                            needs_repaint = true;
                        }
                    }
                });
            }
        });
    }

    if needs_repaint {
        ui.ctx().request_repaint();
    }
}

fn render_section_title(ui: &mut egui::Ui, title: &str, count: usize, stale: bool) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("{title} ({count})"))
                .size(9.5)
                .strong()
                .color(Color32::from_rgb(145, 165, 195)),
        );
        if stale {
            ui.label(
                RichText::new("\u{26A0} Stale")
                    .size(9.5)
                    .color(Color32::from_rgb(235, 125, 95)),
            );
        }
    });
    ui.add_space(2.0);
}

fn has_drawable_icon(icon: &ObjIcon) -> bool {
    match icon {
        ObjIcon::Object(id) => *id > 0,
        ObjIcon::Embedded(_) | ObjIcon::Sheet { .. } => true,
        ObjIcon::None => false,
    }
}

fn paint_icon_with_fallback(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    primary: &ObjIcon,
    fallback: &ObjIcon,
    rect: Rect,
) -> bool {
    if has_drawable_icon(primary) {
        paint_obj_icon(ui, sprite_renderer, primary, rect, Color32::WHITE);
        true
    } else if has_drawable_icon(fallback) {
        paint_obj_icon(ui, sprite_renderer, fallback, rect, Color32::WHITE);
        true
    } else {
        sprite_renderer.draw_embedded_icon(ui, crate::rendering::EmbeddedIcon::Compass, rect);
        false
    }
}

fn render_ultra_compact_pills_body(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    cfg: &OverlaySettings,
    projected: &ProjectedData,
    card_bg: Color32,
) {
    let show_m = cfg.missions_show_missions && !projected.missions.is_empty();
    let show_q = cfg.missions_show_quests && !projected.quests.is_empty();

    if !show_m && !show_q {
        ui.label(row_text(
            empty_state_hint(cfg, projected),
            Color32::from_gray(125),
        ));
        return;
    }

    if show_m {
        render_section_title(ui, "MISSIONS", projected.missions.len(), false);
        wrapped_flow(
            ui,
            "overlay_mission_pills",
            projected.missions.len(),
            egui::vec2(4.0, 3.0),
            |ui, i, row_max_w| {
                let card = &projected.missions[i];
                if card.is_claimable() {
                    render_claimable_mission_pill(ui, sprite_renderer, cfg, card, card_bg)
                } else {
                    render_active_mission_pill(ui, sprite_renderer, card, card_bg, row_max_w)
                }
            },
        );
    }

    if show_m && show_q {
        ui.add_space(5.0);
    }

    if show_q {
        render_section_title(
            ui,
            "DAILY QUESTS",
            projected.quests.len(),
            projected.quests_stale,
        );
        wrapped_flow(
            ui,
            "overlay_quest_pills",
            projected.quests.len(),
            egui::vec2(4.0, 3.0),
            |ui, i, row_max_w| {
                render_quest_pill(
                    ui,
                    sprite_renderer,
                    cfg,
                    &projected.quests[i],
                    projected.primary_seasonal,
                    projected.show_both_quest_sides,
                    projected.quests_stale,
                    card_bg,
                    row_max_w,
                )
            },
        );
    }
}

fn render_claimable_mission_pill(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    cfg: &OverlaySettings,
    card: &OverlayMissionCard,
    card_bg: Color32,
) -> Rect {
    let gold = Color32::from_rgb(245, 200, 65);
    let resp = egui::Frame::NONE
        .fill(card_bg)
        .stroke(Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(245, 200, 65, 205),
        ))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(4, 2))
        .show(ui, |ui| {
            if !card.eligible {
                ui.multiply_opacity(0.55);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let primary_icon = card
                    .objectives
                    .first()
                    .map(|o| &o.icon)
                    .unwrap_or(&card.fallback_icon);
                let (rect, _) = ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
                paint_icon_with_fallback(
                    ui,
                    sprite_renderer,
                    primary_icon,
                    &card.fallback_icon,
                    rect,
                );
                ui.label(RichText::new("CLAIM").size(10.0).strong().color(gold));
                if cfg.missions_show_rewards {
                    for chip in &card.item_rewards {
                        let (r_rect, _) =
                            ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
                        sprite_renderer.draw_outlined_sprite_in_rect_fit_tinted(
                            ui,
                            chip.object_id,
                            r_rect,
                            Color32::WHITE,
                        );
                    }
                }
            });
        });
    overlay_tooltip(ui, &resp.response, &card.tooltip_text());
    resp.response.rect
}

fn render_active_mission_pill(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    card: &OverlayMissionCard,
    card_bg: Color32,
    row_max_w: f32,
) -> Rect {
    let (cr, cg, cb) = card.category.color();
    let border_c = Color32::from_rgba_unmultiplied(cr, cg, cb, 145);
    let objs = card.pill_objectives();
    let is_or = card.one_of && objs.len() > 1;
    let sep = if is_or { "|" } else { "&" };
    let sep_color = if is_or {
        Color32::from_rgb(165, 175, 192)
    } else {
        Color32::from_rgb(130, 210, 245)
    };
    let max_inner_w = (row_max_w - 12.0).max(72.0);

    let resp = egui::Frame::NONE
        .fill(card_bg)
        .stroke(Stroke::new(1.0_f32, border_c))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(4, 2))
        .show(ui, |ui| {
            if !card.eligible {
                ui.multiply_opacity(0.55);
            }
            wrapped_pill_segments(
                ui,
                ("mission_pill_segs", card.uid, objs.len()),
                objs.len(),
                max_inner_w,
                |ui, idx| {
                    let obj = objs[idx];
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.5;
                        if idx > 0 {
                            ui.label(RichText::new(sep).size(10.0).strong().color(sep_color));
                        }
                        if !obj.pill_prefix.is_empty() {
                            ui.label(
                                RichText::new(&obj.pill_prefix)
                                    .size(10.0)
                                    .strong()
                                    .color(Color32::from_rgb(215, 225, 238)),
                            );
                        }
                        if has_drawable_icon(&obj.icon) || has_drawable_icon(&card.fallback_icon) {
                            let (rect, _) =
                                ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
                            paint_icon_with_fallback(
                                ui,
                                sprite_renderer,
                                &obj.icon,
                                &card.fallback_icon,
                                rect,
                            );
                        } else if !obj.label.is_empty() {
                            ui.label(
                                RichText::new(&obj.label)
                                    .size(9.5)
                                    .color(Color32::from_rgb(215, 225, 238)),
                            );
                        }
                        if !obj.pill_qualifier.is_empty() {
                            ui.label(
                                RichText::new(&obj.pill_qualifier)
                                    .size(9.5)
                                    .color(Color32::from_rgb(185, 200, 220)),
                            );
                        }
                        let count_col = if is_or && obj.have > 0 {
                            Color32::from_rgb(250, 215, 95)
                        } else {
                            Color32::WHITE
                        };
                        ui.label(
                            RichText::new(format!("x{}", obj.remaining))
                                .size(10.0)
                                .strong()
                                .color(count_col),
                        );
                    })
                    .response
                    .rect
                },
            );
        });
    overlay_tooltip(ui, &resp.response, &card.tooltip_text());
    resp.response.rect
}

#[allow(clippy::too_many_arguments)]
fn render_quest_pill(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    cfg: &OverlaySettings,
    qrow: &OverlayQuestRow,
    primary_seasonal: bool,
    show_both_sides: bool,
    quests_stale: bool,
    card_bg: Color32,
    row_max_w: f32,
) -> Rect {
    let completable = qrow.completable(primary_seasonal, show_both_sides);
    let highlight_ready = completable && !quests_stale;

    let border_c = if highlight_ready {
        Color32::from_rgba_unmultiplied(70, 225, 145, 185)
    } else if quests_stale {
        Color32::from_rgba_unmultiplied(210, 75, 65, 160)
    } else {
        Color32::from_rgba_unmultiplied(230, 185, 65, 135)
    };

    let active_marks: Vec<&OverlayQuestMark> = if highlight_ready {
        Vec::new()
    } else {
        let pending: Vec<&OverlayQuestMark> = qrow
            .marks
            .iter()
            .filter(|m| !m.met(primary_seasonal, show_both_sides))
            .collect();
        if pending.is_empty() {
            qrow.marks.iter().collect()
        } else {
            pending
        }
    };

    let max_inner_w = (row_max_w - 12.0).max(72.0);
    let show_lead_reward = cfg.quests_show_rewards && qrow.reward_item_id.is_some();

    let resp = egui::Frame::NONE
        .fill(card_bg)
        .stroke(Stroke::new(1.0_f32, border_c))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(4, 2))
        .show(ui, |ui| {
            if quests_stale {
                ui.multiply_opacity(0.60);
            }
            if highlight_ready {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    if let Some(icon_id) = qrow
                        .reward_item_id
                        .or_else(|| qrow.marks.first().map(|m| m.item_id))
                    {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
                        sprite_renderer.draw_outlined_sprite_in_rect_fit_tinted(
                            ui,
                            icon_id,
                            rect,
                            Color32::WHITE,
                        );
                    }
                    ui.label(
                        RichText::new("READY")
                            .size(10.0)
                            .strong()
                            .color(Color32::from_rgb(100, 245, 165)),
                    );
                });
                return;
            }

            let lead = usize::from(show_lead_reward);
            wrapped_pill_segments(
                ui,
                ("quest_pill_segs", &qrow.id, lead + active_marks.len()),
                lead + active_marks.len(),
                max_inner_w,
                |ui, idx| {
                    if show_lead_reward && idx == 0 {
                        let rew_id = qrow.reward_item_id.unwrap_or(0);
                        return ui
                            .horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.5;
                                let (rect, _) =
                                    ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
                                sprite_renderer.draw_outlined_sprite_in_rect_fit_tinted(
                                    ui,
                                    rew_id,
                                    rect,
                                    Color32::WHITE,
                                );
                                ui.label(
                                    RichText::new("\u{2190}")
                                        .size(9.5)
                                        .color(Color32::from_rgb(150, 160, 175)),
                                );
                            })
                            .response
                            .rect;
                    }
                    let mark_idx = idx - lead;
                    let m = active_marks[mark_idx];
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.5;
                        if mark_idx > 0 {
                            ui.label(
                                RichText::new("&")
                                    .size(10.0)
                                    .strong()
                                    .color(Color32::from_rgb(130, 210, 245)),
                            );
                        }
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
                        sprite_renderer.draw_outlined_sprite_in_rect_fit_tinted(
                            ui,
                            m.item_id,
                            rect,
                            Color32::WHITE,
                        );
                        if show_both_sides {
                            let s_rem = m.need.saturating_sub(m.seasonal_have);
                            let r_rem = m.need.saturating_sub(m.regular_have);
                            if s_rem > 0 {
                                ui.label(
                                    RichText::new(format!("S:x{s_rem}"))
                                        .size(9.5)
                                        .strong()
                                        .color(Color32::from_rgb(80, 215, 195)),
                                );
                            }
                            if r_rem > 0 {
                                ui.label(
                                    RichText::new(format!("R:x{r_rem}"))
                                        .size(9.5)
                                        .strong()
                                        .color(Color32::from_rgb(245, 215, 110)),
                                );
                            }
                        } else {
                            let rem = m.remaining_primary(primary_seasonal);
                            ui.label(
                                RichText::new(format!("x{rem}"))
                                    .size(10.0)
                                    .strong()
                                    .color(Color32::from_rgb(245, 215, 110)),
                            );
                        }
                    })
                    .response
                    .rect
                },
            );
        });

    overlay_tooltip(
        ui,
        &resp.response,
        &qrow.tooltip_text(primary_seasonal, show_both_sides, quests_stale),
    );
    resp.response.rect
}

#[cfg(test)]
mod tests {
    use super::*;
    use realmhound_core::api::{parse_client_seasons, parse_player_missions, ProgEntry};

    use crate::processing::mission_tracker::MissionTracker;

    fn sample_input<'a>(
        view: &'a MissionView,
        gen: u64,
        hidden_missions: &'a HashSet<i64>,
        quests: &'a [QuestData],
        hidden_quests: &'a HashSet<String>,
        item_counts: Option<&'a HashMap<i32, (u32, u32)>>,
        taskbar: &'a TaskbarSettings,
        account_data: &'a AccountData,
    ) -> MissionsOverlayInput<'a> {
        MissionsOverlayInput {
            mission_view: view,
            mission_gen: gen,
            hidden_missions,
            quests,
            quests_revision: 1,
            hidden_quests,
            item_counts,
            quest_mark_mode: QuestMarkProgressMode::Seasonal,
            taskbar_settings: taskbar,
            quests_stale: false,
            account_data,
            account_epoch: 1,
            char_epoch: (1, 1),
            live_char_id: None,
            is_seasonal_char: true,
        }
    }

    #[test]
    fn and_and_or_missions_keep_every_condition_without_truncation() {
        let defs = r#"{
            "seasons": [{
                "id": 52, "name": "Test Season", "current": 1, "available": 1,
                "missions": [
                    {
                        "id": 1, "name": "Four-Way AND", "participants": 2,
                        "conds": [
                            { "type": 3, "target": "Magic Woods", "amount": 2 },
                            { "type": 3, "target": "Snake Pit", "amount": 2 },
                            { "type": 3, "target": "Sprite World", "amount": 2 },
                            { "type": 3, "target": "Undead Lair", "amount": 2 }
                        ],
                        "rewards": [{ "type": 1, "target": "", "amount": 1000000 }]
                    },
                    {
                        "id": 2, "name": "Five-Way OR", "participants": 2,
                        "condSpread": "11111",
                        "conds": [
                            { "type": 3, "target": "Davy Jones' Locker", "amount": 4 },
                            { "type": 3, "target": "Ocean Trench", "amount": 4 },
                            { "type": 3, "target": "Puppet Master's Encore", "amount": 4 },
                            { "type": 3, "target": "Mountain Temple", "amount": 4 },
                            { "type": 3, "target": "The Crawling Depths", "amount": 4 }
                        ],
                        "rewards": [{ "type": 1, "target": "", "amount": 2000000 }]
                    }
                ]
            }]
        }"#;
        let mut tracker = MissionTracker::new();
        tracker.apply_definitions(parse_client_seasons(defs).unwrap());
        // Partial progress on option 2 of the OR mission must NOT collapse away the other 4 options.
        tracker.apply_player_missions(parse_player_missions(
            "<Missions><TreesUnlocked>52</TreesUnlocked>\
             <Season id=\"52\">1,0:0:0:0,0|2,0:2:0:0:0,0</Season></Missions>",
        ));

        let view = tracker.build_view();
        let cfg = OverlaySettings::default();
        let hidden_m = HashSet::new();
        let hidden_q = HashSet::new();
        let taskbar = TaskbarSettings::default();
        let account = AccountData::default();
        let input = sample_input(
            &view,
            tracker.generation(),
            &hidden_m,
            &[],
            &hidden_q,
            None,
            &taskbar,
            &account,
        );

        let projected = project_overlay_data(&cfg, &input);
        assert_eq!(projected.missions.len(), 2);

        let and_card = projected
            .missions
            .iter()
            .find(|c| c.name == "Four-Way AND")
            .unwrap();
        assert!(!and_card.one_of);
        assert_eq!(
            and_card.pill_objectives().len(),
            4,
            "all 4 AND conditions must be surfaced without (+N) truncation"
        );

        let or_card = projected
            .missions
            .iter()
            .find(|c| c.name == "Five-Way OR")
            .unwrap();
        assert!(or_card.one_of);
        assert_eq!(
            or_card.pill_objectives().len(),
            5,
            "all 5 OR alternatives must stay visible even after partial progress"
        );
    }

    #[test]
    fn live_completion_and_unlock_always_update_overlay_even_with_single_pinned_mission() {
        let defs = r#"{
            "seasons": [{
                "id": 55, "name": "Live Unlock Tree", "current": 1, "available": 1,
                "missions": [
                    {
                        "id": 1, "name": "Root Mission", "participants": 255,
                        "conds": [{ "type": 2, "target": "", "amount": 10 }],
                        "rewards": [{ "type": 1, "target": "", "amount": 1000 }]
                    },
                    {
                        "id": 2, "name": "Unlocked Child", "participants": 255,
                        "parentsStr": "1",
                        "conds": [{ "type": 3, "target": "Snake Pit", "amount": 3 }],
                        "rewards": [{ "type": 1, "target": "", "amount": 2000 }]
                    },
                    {
                        "id": 3, "name": "Side Mission", "participants": 255,
                        "conds": [{ "type": 3, "target": "Sprite World", "amount": 5 }],
                        "rewards": [{ "type": 1, "target": "", "amount": 1500 }]
                    }
                ]
            }]
        }"#;
        let mut tracker = MissionTracker::new();
        tracker.apply_definitions(parse_client_seasons(defs).unwrap());
        tracker.apply_player_missions(parse_player_missions(
            "<Missions><TreesUnlocked>55</TreesUnlocked>\
             <LockedMissions>;55,2</LockedMissions>\
             <Season id=\"55\">1,5,0|2,0,0|3,1,0</Season></Missions>",
        ));

        // Even if the user turned off Taskbar `track_missions` and only pinned mission 3,
        // default OverlaySettings (`AllInProgress`) must still show all active missions.
        let mut taskbar = TaskbarSettings {
            track_missions: false,
            ..Default::default()
        };
        taskbar.set_mission_tracked((55i64 << 32) | 3, true);

        let cfg = OverlaySettings::default();
        let hidden_m = HashSet::new();
        let hidden_q = HashSet::new();
        let account = AccountData::default();
        let mut overlay = MissionsOverlay::default();

        let v1 = tracker.build_view();
        overlay.refresh(
            &cfg,
            &sample_input(
                &v1,
                tracker.generation(),
                &hidden_m,
                &[],
                &hidden_q,
                None,
                &taskbar,
                &account,
            ),
        );
        assert_eq!(overlay.projected.missions.len(), 2);
        assert!(overlay
            .projected
            .missions
            .iter()
            .all(|m| !m.is_claimable() && m.name != "Unlocked Child"));

        // Live packet-165 completes Root Mission (5 + 5 = 10/10): Root becomes Claimable
        // and Unlocked Child transitions from Locked -> InProgress on the next refresh.
        tracker.apply_prog(&ProgEntry {
            season_id: 55,
            mission_id: 1,
            values: vec![5],
        });
        let v2 = tracker.build_view();
        overlay.refresh(
            &cfg,
            &sample_input(
                &v2,
                tracker.generation(),
                &hidden_m,
                &[],
                &hidden_q,
                None,
                &taskbar,
                &account,
            ),
        );
        assert_eq!(overlay.projected.missions.len(), 3);
        let root = overlay
            .projected
            .missions
            .iter()
            .find(|m| m.name == "Root Mission")
            .unwrap();
        assert!(root.is_claimable());
        assert!(overlay
            .projected
            .missions
            .iter()
            .any(|m| m.name == "Unlocked Child" && m.state == MissionState::InProgress));

        // Live claim ack claims Root Mission: Root disappears and Unlocked Child remains active.
        tracker.record_claim_request(4, 55, 1);
        tracker.confirm_claim(4, true);
        let v3 = tracker.build_view();
        overlay.refresh(
            &cfg,
            &sample_input(
                &v3,
                tracker.generation(),
                &hidden_m,
                &[],
                &hidden_q,
                None,
                &taskbar,
                &account,
            ),
        );
        assert_eq!(overlay.projected.missions.len(), 2);
        assert!(overlay
            .projected
            .missions
            .iter()
            .all(|m| m.name != "Root Mission"));
        assert!(overlay
            .projected
            .missions
            .iter()
            .any(|m| m.name == "Unlocked Child"));
    }

    #[test]
    fn completable_daily_quest_stays_visible_and_marks_ready() {
        let q = QuestData {
            id: "chest_1".to_string(),
            name: "Mighty Quest".to_string(),
            description: String::new(),
            expiration: String::new(),
            category: 7,
            unknown_int: 0,
            requirements: vec![7741, 7741, 7739, 7739],
            rewards: vec![1234],
            completed: false,
            item_of_choice: false,
            repeatable: false,
        };
        let mut counts = HashMap::new();
        counts.insert(7741, (2, 0));
        counts.insert(7739, (2, 0));

        let view = MissionView::default();
        let cfg = OverlaySettings {
            quests_source: OverlayQuestFilterSource::AllDailyQuests,
            ..Default::default()
        };
        let hidden_m = HashSet::new();
        let hidden_q = HashSet::new();
        let taskbar = TaskbarSettings::default();
        let account = AccountData::default();
        let input = sample_input(
            &view,
            0,
            &hidden_m,
            std::slice::from_ref(&q),
            &hidden_q,
            Some(&counts),
            &taskbar,
            &account,
        );

        let projected = project_overlay_data(&cfg, &input);
        assert_eq!(projected.quests.len(), 1);
        assert!(projected.quests[0]
            .completable(projected.primary_seasonal, projected.show_both_quest_sides));
    }

    #[test]
    fn headless_pills_and_cards_render_and_wrap_without_overflow_or_cutoff() {
        let defs = r#"{
            "seasons": [{
                "id": 52, "name": "Wrap Test", "current": 1, "available": 1,
                "missions": [
                    {
                        "id": 1, "name": "Eight-Way AND", "participants": 2,
                        "conds": [
                            { "type": 3, "target": "D1", "amount": 2 },
                            { "type": 3, "target": "D2", "amount": 2 },
                            { "type": 3, "target": "D3", "amount": 2 },
                            { "type": 3, "target": "D4", "amount": 2 },
                            { "type": 3, "target": "D5", "amount": 2 },
                            { "type": 3, "target": "D6", "amount": 2 },
                            { "type": 3, "target": "D7", "amount": 2 },
                            { "type": 3, "target": "D8", "amount": 2 }
                        ],
                        "rewards": [{ "type": 1, "target": "", "amount": 500000 }]
                    },
                    {
                        "id": 2, "name": "Claimable One", "participants": 255,
                        "conds": [{ "type": 2, "target": "", "amount": 10 }],
                        "rewards": [{ "type": 1, "target": "", "amount": 100000 }]
                    }
                ]
            }]
        }"#;
        let mut tracker = MissionTracker::new();
        tracker.apply_definitions(parse_client_seasons(defs).unwrap());
        tracker.apply_player_missions(parse_player_missions(
            "<Missions><TreesUnlocked>52</TreesUnlocked>\
             <Season id=\"52\">1,0:0:0:0:0:0:0:0,0|2,10,0</Season></Missions>",
        ));
        let view = tracker.build_view();
        let q = QuestData {
            id: "q_ready".to_string(),
            name: "Ready Chest".to_string(),
            description: String::new(),
            expiration: String::new(),
            category: 7,
            unknown_int: 0,
            requirements: vec![101, 101],
            rewards: vec![202],
            completed: false,
            item_of_choice: false,
            repeatable: false,
        };
        let mut counts = HashMap::new();
        counts.insert(101, (2, 0));

        let mut cfg = OverlaySettings {
            missions_display_mode: OverlayMissionsDisplayMode::UltraCompactPills,
            quests_source: OverlayQuestFilterSource::AllDailyQuests,
            ..Default::default()
        };
        let hidden_m = HashSet::new();
        let hidden_q = HashSet::new();
        let taskbar = TaskbarSettings::default();
        let account = AccountData::default();
        let mut overlay = MissionsOverlay::default();
        overlay.refresh(
            &cfg,
            &sample_input(
                &view,
                tracker.generation(),
                &hidden_m,
                std::slice::from_ref(&q),
                &hidden_q,
                Some(&counts),
                &taskbar,
                &account,
            ),
        );

        let ctx = egui::Context::default();
        let mut sprites = SpriteRenderer::new();
        let narrow_input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(220.0, 400.0),
            )),
            ..Default::default()
        };

        // Run 2 frames in UltraCompactPills mode so measured widths settle, then
        // 1 frame in CompactCards mode after instant mode toggle.
        for mode in [
            OverlayMissionsDisplayMode::UltraCompactPills,
            OverlayMissionsDisplayMode::UltraCompactPills,
            OverlayMissionsDisplayMode::CompactCards,
        ] {
            cfg.missions_display_mode = mode;
            let _ = ctx.run(narrow_input(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut hits = HitRegions::default();
                    let mut content = MissionsContent {
                        overlay: &mut overlay,
                        cfg: &mut cfg,
                    };
                    content.body(ui, &mut sprites, &mut hits);
                });
            });
        }
    }
}
