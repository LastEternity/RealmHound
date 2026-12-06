//! Notes scratchpad overlay body.
//!
//! Provides a persistent scratchpad over the game client. While locked, the
//! notes are rendered as scrollable text that passes clicks straight through to
//! the game (except its scrollbar and title bar). Unlocking enables direct
//! multiline editing and keyboard focus, saving automatically once typing
//! pauses or when the overlay/app closes.

use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, FontId, RichText};

use crate::rendering::SpriteRenderer;

use super::{overlay_tooltip, row_text, scrollbar_hit, HitRegions, OverlayContent};

/// Copy-to-clipboard glyph verified in the bundled font stack.
pub(super) const COPY_GLYPH: &str = "\u{1F4CB}";

/// Idle pause after typing before notes are flushed to disk.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(600);

#[derive(Default)]
pub(super) struct NotesOverlay {
    dirty_since: Option<Instant>,
    copy_requested: bool,
}

impl NotesOverlay {
    /// True when unsaved edits have settled past [`SAVE_DEBOUNCE`], or immediately
    /// when `force` is set (on exit).
    pub(super) fn take_save_ready(&mut self, force: bool) -> bool {
        let Some(since) = self.dirty_since else {
            return false;
        };
        if force || since.elapsed() >= SAVE_DEBOUNCE {
            self.dirty_since = None;
            true
        } else {
            false
        }
    }

    pub(super) fn has_unsaved(&self) -> bool {
        self.dirty_since.is_some()
    }
}

pub(super) struct NotesContent<'a> {
    pub overlay: &'a mut NotesOverlay,
    pub text: &'a mut String,
    pub locked: bool,
    pub native_title: &'a str,
}

impl OverlayContent for NotesContent<'_> {
    fn title_extras(&mut self, ui: &mut egui::Ui) {
        if self.text.is_empty() {
            return;
        }
        let response = ui.add(
            egui::Button::new(
                RichText::new(COPY_GLYPH)
                    .size(11.0)
                    .color(Color32::from_gray(150)),
            )
            .frame(false)
            .min_size(egui::vec2(16.0, 0.0)),
        );
        overlay_tooltip(ui, &response, "Copy notes to clipboard");
        if response.clicked() {
            self.overlay.copy_requested = true;
        }
    }

    fn body(&mut self, ui: &mut egui::Ui, _sprites: &mut SpriteRenderer, hits: &mut HitRegions) {
        if std::mem::take(&mut self.overlay.copy_requested) {
            ui.ctx().copy_text(self.text.clone());
        }

        let locked = self.locked;
        let native_title = self.native_title;
        let output = super::scroll_rows(ui, "overlay_notes_scroll", |ui| {
            if locked {
                if self.text.trim().is_empty() {
                    ui.label(row_text(
                        "No notes yet — unlock the overlay to type notes",
                        Color32::from_gray(125),
                    ));
                } else {
                    ui.add(
                        egui::Label::new(
                            RichText::new(self.text.as_str())
                                .font(FontId::proportional(11.5))
                                .color(Color32::from_rgb(225, 232, 242)),
                        )
                        .wrap(),
                    );
                }
            } else {
                let min_rows = ((ui.available_height() / 16.0).floor() as usize).max(4);
                let edit = egui::TextEdit::multiline(self.text)
                    .id_salt("overlay_live_notes_editor")
                    .hint_text("Type notes here… (saved automatically)")
                    .font(FontId::proportional(11.5))
                    .text_color(Color32::from_rgb(225, 232, 242))
                    .desired_width(f32::INFINITY)
                    .desired_rows(min_rows)
                    .frame(true);
                let resp = ui.add(edit);
                if resp.clicked() {
                    super::platform::focus_window(native_title);
                    resp.request_focus();
                }
                if resp.changed() {
                    self.overlay.dirty_since = Some(Instant::now());
                }
            }
        });
        if let Some(bar) = scrollbar_hit(&output) {
            hits.add(bar);
        }
    }
}
