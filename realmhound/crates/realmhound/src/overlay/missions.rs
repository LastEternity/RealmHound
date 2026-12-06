//! Missions & Daily Quests overlay body.
//!
//! Displays tracked or active seasonal/crucible/regular missions alongside
//! Tinkerer daily quests. Supports both Compact Cards (progress bars + mark
//! chips) and Ultra-Compact Icon Pills, sharing the projection helpers of the
//! Missions, Quests, and Taskbar panels.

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
use crate::panels::taskbar::{
    build_quest_task, build_taskbar_items, ChainGroup, CombinedTask, MissionTask, QuestTask,
    TaskbarItem, TaskbarTask,
};
use crate::processing::{
    MissionCategory, MissionEntryView, MissionView, ObjectiveKind, RewardView,
};
use crate::rendering::SpriteRenderer;

use super::{overlay_tooltip, row_text, scrollbar_hit, HitRegions, OverlayContent};

/// Layout-mode toggle glyph verified in the bundled font stack.
pub(super) const MODE_GLYPH: &str = "\u{25A4}";

const MAX_MISSIONS: usize = 50;
const MAX_QUESTS: usize = 20;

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
    pub live_char_id: Option<i32>,
    pub is_seasonal_char: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct TaskConfigKey {
    display_mode: OverlayMissionsDisplayMode,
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
            display_mode: cfg.missions_display_mode,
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
    have: i32,
    need: i32,
    is_choice: bool,
}

#[derive(Clone)]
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
    eligible: bool,
    fraction: f32,
    objectives: Vec<OverlayObjectiveBar>,
    bxp: i64,
    item_rewards: Vec<OverlayRewardChip>,
}

#[derive(Clone)]
struct OverlayQuestMark {
    item_id: i32,
    need: u32,
    seasonal_have: u32,
    regular_have: u32,
}

#[derive(Clone)]
struct OverlayQuestRow {
    name: String,
    reward_item_id: Option<i32>,
    marks: Vec<OverlayQuestMark>,
    seasonal_completable: bool,
    regular_completable: bool,
    total_have_primary: u32,
    total_need: u32,
}

#[derive(Clone, Default)]
struct ProjectedData {
    missions: Vec<OverlayMissionCard>,
    quests: Vec<OverlayQuestRow>,
    pills: Vec<TaskbarItem>,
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
    pub(super) fn refresh(&mut self, cfg: &OverlaySettings, input: &MissionsOverlayInput<'_>) {
        let task_cfg = TaskConfigKey::from_settings(cfg);
        let needs_reproject = self.cache_key.as_ref().is_none_or(|k| {
            k.mission_gen != input.mission_gen
                || k.account_epoch != input.account_epoch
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
                    render_ultra_compact_pills_body(ui, sprites, projected, card_bg);
                }
            }
        });
        if let Some(bar) = scrollbar_hit(&output) {
            hits.add(bar);
        }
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

    let pills = if cfg.missions_display_mode == OverlayMissionsDisplayMode::UltraCompactPills {
        project_pills(cfg, input, counts, current_char, primary_seasonal)
    } else {
        Vec::new()
    };

    ProjectedData {
        missions,
        quests,
        pills,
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
    // A claimable mission doesn't count: once the tracked mission completes,
    // its replacement (untracked) must still appear.
    let any_tracked = entries.iter().any(|e| {
        let uid = e.uid();
        e.state != MissionState::Claimable
            && input.taskbar_settings.mission_tracked(uid)
            && !input.hidden_missions.contains(&uid)
    });

    let use_tracked_filter = match cfg.missions_source {
        OverlayMissionFilterSource::TrackedOnly => true,
        OverlayMissionFilterSource::TrackedOrActive => any_tracked,
        OverlayMissionFilterSource::AllInProgress => false,
    };

    let mut cards = Vec::new();
    for e in entries {
        let uid = e.uid();
        if input.hidden_missions.contains(&uid) {
            continue;
        }
        if use_tracked_filter
            && !input.taskbar_settings.mission_tracked(uid)
            && e.state != MissionState::Claimable
        {
            continue;
        }
        if on_cooldown(e) {
            continue;
        }
        match e.state {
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
        let obj_indices = select_objective_indices(e);
        let objectives: Vec<OverlayObjectiveBar> = obj_indices
            .into_iter()
            .filter_map(|idx| {
                let o = e.objectives.get(idx)?;
                if o.need <= 0 {
                    return None;
                }
                Some(OverlayObjectiveBar {
                    icon: obj_icon(o, &fallback),
                    label: short_objective_label(o, &e.desc),
                    have: o.have.clamp(0, o.need),
                    need: o.need,
                    is_choice: e.one_of && e.objectives.len() > 1,
                })
            })
            .collect();

        if objectives.is_empty() && e.state != MissionState::Claimable {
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
            state: e.state,
            eligible,
            fraction: completion_fraction(e),
            objectives,
            bxp,
            item_rewards,
        });
    }

    cards.sort_by(|a, b| {
        let a_claim = a.state == MissionState::Claimable;
        let b_claim = b.state == MissionState::Claimable;
        b_claim
            .cmp(&a_claim)
            .then_with(|| b.eligible.cmp(&a.eligible))
            .then_with(|| b.fraction.total_cmp(&a.fraction))
            .then_with(|| a.category.order().cmp(&b.category.order()))
            .then_with(|| a.uid.cmp(&b.uid))
    });

    cards.truncate(MAX_MISSIONS);
    cards
}

/// Cards always list every option of an OR mission, as the game does;
/// collapsing to the best option hid choices the player may still pick.
fn select_objective_indices(e: &MissionEntryView) -> Vec<usize> {
    (0..e.objectives.len()).collect()
}

fn short_objective_label(o: &crate::processing::ObjectiveView, mission_desc: &str) -> String {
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
        let (_section_title, is_daily) = quest_section_info(q);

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
            OverlayQuestFilterSource::AllDailyQuests => is_daily || is_chest,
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
        let a_ready = if show_both_sides {
            a.seasonal_completable || a.regular_completable
        } else if primary_seasonal {
            a.seasonal_completable
        } else {
            a.regular_completable
        };
        let b_ready = if show_both_sides {
            b.seasonal_completable || b.regular_completable
        } else if primary_seasonal {
            b.seasonal_completable
        } else {
            b.regular_completable
        };
        let fa = a.total_have_primary as f32 / a.total_need as f32;
        let fb = b.total_have_primary as f32 / b.total_need as f32;
        b_ready.cmp(&a_ready).then_with(|| fb.total_cmp(&fa))
    });

    rows.truncate(MAX_QUESTS);
    rows
}

fn project_pills(
    cfg: &OverlaySettings,
    input: &MissionsOverlayInput<'_>,
    counts: &HashMap<i32, (u32, u32)>,
    current_char: Option<CurrentChar>,
    primary_seasonal: bool,
) -> Vec<TaskbarItem> {
    let any_tracked_mission = input.mission_view.entries.iter().any(|e| {
        let uid = e.uid();
        e.state != MissionState::Claimable
            && input.taskbar_settings.mission_tracked(uid)
            && !input.hidden_missions.contains(&uid)
    });
    let use_tracked_missions = match cfg.missions_source {
        OverlayMissionFilterSource::TrackedOnly => true,
        OverlayMissionFilterSource::TrackedOrActive => any_tracked_mission,
        OverlayMissionFilterSource::AllInProgress => false,
    };

    let any_tracked_chest = input.quests.iter().any(|q| {
        is_daily_chest_quest(q)
            && !input.hidden_quests.contains(&q.id)
            && input.taskbar_settings.quest_tracked(&q.id)
    });

    let quest_tasks: Vec<QuestTask> = if cfg.missions_show_quests {
        input
            .quests
            .iter()
            .filter(|q| {
                if input.hidden_quests.contains(&q.id) {
                    return false;
                }
                let is_chest = is_daily_chest_quest(q);
                match cfg.quests_source {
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
                    OverlayQuestFilterSource::AllDailyQuests => is_chest || quest_section_info(q).1,
                }
            })
            .filter_map(|q| {
                build_quest_task(
                    q,
                    |id| counts.get(&id).copied().unwrap_or((0, 0)),
                    primary_seasonal,
                    input.quest_mark_mode,
                )
            })
            .collect()
    } else {
        Vec::new()
    };

    build_taskbar_items(
        input.mission_view,
        |uid| {
            if !cfg.missions_show_missions || input.hidden_missions.contains(&uid) {
                return false;
            }
            if use_tracked_missions {
                input.taskbar_settings.mission_tracked(uid)
            } else {
                true
            }
        },
        quest_tasks,
        current_char,
        true,
    )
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
        let hint = if !projected.defs_loaded && cfg.missions_show_missions {
            "No missions/quests loaded yet — press Refresh or visit the Tinkerer"
        } else {
            "No matching missions or daily quests"
        };
        ui.label(row_text(hint, Color32::from_gray(125)));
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

fn render_single_mission_card(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    cfg: &OverlaySettings,
    card: &OverlayMissionCard,
    card_bg: Color32,
) {
    let (cr, cg, cb) = card.category.color();
    let cat_color = Color32::from_rgb(cr, cg, cb);
    let is_claimable = card.state == MissionState::Claimable;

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

                    let short_cat = match card.category {
                        MissionCategory::Regular => "REG",
                        MissionCategory::Seasonal => "SSN",
                        MissionCategory::Crucible => "CRU",
                        MissionCategory::Event => "EVT",
                    };
                    egui::Frame::NONE
                        .fill(Color32::from_rgba_unmultiplied(cr, cg, cb, 40))
                        .corner_radius(CornerRadius::same(2))
                        .inner_margin(Margin::symmetric(3, 0))
                        .show(ui, |ui| {
                            ui.label(RichText::new(short_cat).size(8.5).strong().color(cat_color));
                        });

                    if cfg.missions_show_names {
                        let title = if card.name.is_empty() {
                            &card.desc
                        } else {
                            &card.name
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(title)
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
                            for chip in card.item_rewards.iter().take(2).rev() {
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

            for (idx, obj) in card.objectives.iter().enumerate() {
                if idx > 0 {
                    ui.add_space(2.0);
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    let (icon_rect, _) =
                        ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
                    paint_obj_icon(ui, sprite_renderer, &obj.icon, icon_rect, Color32::WHITE);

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
                    let prefix = if obj.is_choice { "OR: " } else { "" };
                    let lbl_str = format!("{prefix}{}", obj.label);
                    let lbl_galley = ui.painter().layout_no_wrap(
                        lbl_str,
                        font,
                        Color32::from_rgb(225, 232, 242),
                    );
                    let clip_rect = Rect::from_min_size(
                        bar_rect.min,
                        egui::vec2(max_lbl_w + 4.0, bar_rect.height()),
                    );
                    ui.painter().with_clip_rect(clip_rect).galley(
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
    let completable = if show_both_sides {
        qrow.seasonal_completable || qrow.regular_completable
    } else if primary_seasonal {
        qrow.seasonal_completable
    } else {
        qrow.regular_completable
    };
    let highlight_ready = completable && !quests_stale;

    let border_c = if highlight_ready {
        Color32::from_rgba_unmultiplied(70, 225, 145, 175)
    } else if quests_stale {
        Color32::from_rgba_unmultiplied(215, 85, 70, 120)
    } else {
        Color32::from_rgba_unmultiplied(90, 110, 140, 75)
    };

    egui::Frame::NONE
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
                        let trimmed = qrow.name.trim();
                        let display_name = if trimmed.is_empty() {
                            "Daily Quest"
                        } else {
                            trimmed
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(display_name)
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
                ("overlay_quest_marks", &qrow.name),
                lead + qrow.marks.len(),
                egui::vec2(4.0, 2.0),
                |ui, i| {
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

fn wrapped_flow(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    count: usize,
    gap: Vec2,
    mut render_item: impl FnMut(&mut egui::Ui, usize) -> Rect,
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
                    let w = render_item(ui, i).width();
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

fn render_ultra_compact_pills_body(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    projected: &ProjectedData,
    card_bg: Color32,
) {
    let (quest_pills, mission_pills): (Vec<&TaskbarItem>, Vec<&TaskbarItem>) = projected
        .pills
        .iter()
        .partition(|item| matches!(item, TaskbarItem::Single(TaskbarTask::Quest(_))));
    let mission_pills = &mission_pills[..mission_pills.len().min(MAX_MISSIONS)];
    let quest_pills = &quest_pills[..quest_pills.len().min(MAX_QUESTS)];
    let claimables: Vec<&OverlayMissionCard> = projected
        .missions
        .iter()
        .filter(|c| c.state == MissionState::Claimable)
        .collect();

    if mission_pills.is_empty() && quest_pills.is_empty() && claimables.is_empty() {
        ui.label(row_text("No active pills", Color32::from_gray(125)));
        return;
    }

    let n_claim = claimables.len();
    if n_claim + mission_pills.len() > 0 {
        render_section_title(ui, "MISSIONS", n_claim + mission_pills.len(), false);
        wrapped_flow(
            ui,
            "overlay_mission_pills",
            n_claim + mission_pills.len(),
            egui::vec2(4.0, 3.0),
            |ui, i| {
                if i < n_claim {
                    render_claimable_pill(ui, sprite_renderer, claimables[i], card_bg)
                } else {
                    render_single_compact_pill(
                        ui,
                        sprite_renderer,
                        mission_pills[i - n_claim],
                        projected.quests_stale,
                        card_bg,
                    )
                }
            },
        );
    }

    if n_claim + mission_pills.len() > 0 && !quest_pills.is_empty() {
        ui.add_space(5.0);
    }

    if !quest_pills.is_empty() {
        render_section_title(
            ui,
            "DAILY QUESTS",
            quest_pills.len(),
            projected.quests_stale,
        );
        wrapped_flow(
            ui,
            "overlay_quest_pills",
            quest_pills.len(),
            egui::vec2(4.0, 3.0),
            |ui, i| {
                render_single_compact_pill(
                    ui,
                    sprite_renderer,
                    quest_pills[i],
                    projected.quests_stale,
                    card_bg,
                )
            },
        );
    }
}

/// Gold pill for a completed mission that has yet to be claimed.
fn render_claimable_pill(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    card: &OverlayMissionCard,
    card_bg: Color32,
) -> Rect {
    let gold = Color32::from_rgb(245, 200, 65);
    egui::Frame::NONE
        .fill(card_bg)
        .stroke(Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(245, 200, 65, 200),
        ))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(4, 2))
        .show(ui, |ui| {
            if !card.eligible {
                ui.multiply_opacity(0.55);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                if let Some(obj) = card.objectives.first() {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
                    paint_obj_icon(ui, sprite_renderer, &obj.icon, rect, Color32::WHITE);
                }
                ui.label(RichText::new("CLAIM").size(10.0).strong().color(gold));
            });
        })
        .response
        .rect
}

fn render_single_compact_pill(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    item: &TaskbarItem,
    quests_stale: bool,
    card_bg: Color32,
) -> Rect {
    let eligible = item.eligible();
    let border_c = match item {
        TaskbarItem::Single(TaskbarTask::Mission(m)) => {
            let (r, g, b) = m.entry.category.color();
            Color32::from_rgba_unmultiplied(r, g, b, 130)
        }
        TaskbarItem::Single(TaskbarTask::Quest(_)) => {
            if quests_stale {
                Color32::from_rgba_unmultiplied(210, 75, 65, 160)
            } else {
                Color32::from_rgba_unmultiplied(230, 185, 65, 130)
            }
        }
        TaskbarItem::Combined(_) | TaskbarItem::Chain(_) => {
            Color32::from_rgba_unmultiplied(85, 195, 240, 145)
        }
    };

    egui::Frame::NONE
        .fill(card_bg)
        .stroke(Stroke::new(1.0_f32, border_c))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(4, 2))
        .show(ui, |ui| {
            if !eligible {
                ui.multiply_opacity(0.55);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                match item {
                    TaskbarItem::Single(TaskbarTask::Mission(m)) => {
                        render_mission_task_inline(ui, sprite_renderer, m);
                    }
                    TaskbarItem::Single(TaskbarTask::Quest(q)) => {
                        render_quest_task_inline(ui, sprite_renderer, q);
                    }
                    TaskbarItem::Combined(c) => {
                        render_combined_task_inline(ui, sprite_renderer, c);
                    }
                    TaskbarItem::Chain(ch) => {
                        render_chain_group_inline(ui, sprite_renderer, ch);
                    }
                }
            });
        })
        .response
        .rect
}

fn render_mission_task_inline(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    m: &MissionTask,
) {
    let sep = if m.choice { "|" } else { "+" };
    for (i, obj) in m.objs.iter().take(3).enumerate() {
        if i > 0 {
            ui.label(
                RichText::new(sep)
                    .size(10.0)
                    .color(Color32::from_rgb(150, 160, 175)),
            );
        }
        if !obj.prefix.is_empty() {
            ui.label(
                RichText::new(&obj.prefix)
                    .size(10.0)
                    .strong()
                    .color(Color32::from_rgb(215, 225, 238)),
            );
        }
        let (rect, _) = ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
        paint_obj_icon(ui, sprite_renderer, &obj.icon, rect, Color32::WHITE);
        ui.label(
            RichText::new(format!("x{}", obj.remaining))
                .size(10.0)
                .strong()
                .color(Color32::WHITE),
        );
    }
}

fn render_quest_task_inline(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    q: &QuestTask,
) {
    for (i, m) in q.marks.iter().take(3).enumerate() {
        if i > 0 {
            ui.label(
                RichText::new("+")
                    .size(10.0)
                    .color(Color32::from_rgb(150, 160, 175)),
            );
        }
        let (rect, _) = ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
        sprite_renderer.draw_outlined_sprite_in_rect_fit_tinted(
            ui,
            m.mark_id,
            rect,
            Color32::WHITE,
        );
        ui.label(
            RichText::new(format!("x{}", m.remaining))
                .size(10.0)
                .strong()
                .color(Color32::from_rgb(245, 215, 110)),
        );
    }
}

fn render_combined_task_inline(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    c: &CombinedTask,
) {
    for (i, v) in c.variants.iter().take(3).enumerate() {
        if i > 0 {
            ui.label(
                RichText::new("|")
                    .size(10.0)
                    .color(Color32::from_rgb(150, 160, 175)),
            );
        }
        let (rect, _) = ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
        paint_obj_icon(ui, sprite_renderer, &v.portal_icon, rect, Color32::WHITE);
        ui.label(
            RichText::new(format!("x{}", v.dungeon_runs))
                .size(10.0)
                .strong()
                .color(Color32::from_rgb(110, 230, 255)),
        );
    }
}

fn render_chain_group_inline(
    ui: &mut egui::Ui,
    sprite_renderer: &mut SpriteRenderer,
    ch: &ChainGroup,
) {
    if let Some(first) = ch.members.first() {
        match &first.task {
            TaskbarTask::Mission(m) => render_mission_task_inline(ui, sprite_renderer, m),
            TaskbarTask::Quest(q) => render_quest_task_inline(ui, sprite_renderer, q),
        }
        if ch.members.len() > 1 {
            ui.label(
                RichText::new(format!("(+{})", ch.members.len() - 1))
                    .size(9.5)
                    .color(Color32::from_rgb(140, 210, 245)),
            );
        }
    }
}
