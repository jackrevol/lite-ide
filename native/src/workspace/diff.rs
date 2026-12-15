use super::*;

impl TreeState {
    pub(super) fn close_file(&mut self, path: &str, error: &mut Option<String>) {
        let index = self
            .panel
            .diffs
            .iter()
            .position(|p| p == path)
            .unwrap_or(self.panel.diffs.len());
        self.panel.diffs.retain(|p| p != path);
        if !self.diff.as_ref().is_some_and(|d| d.0 == path) {
            return;
        }
        self.clear_diff();
        if let Some(next) = self
            .panel
            .diffs
            .get(index)
            .or_else(|| self.panel.diffs.last())
            && let Some(i) = self.files.iter().position(|f| &f.path == next)
        {
            *error = self.open_file(i).err().map(|e| e.to_string());
        }
    }

    pub(super) fn diff_view(&mut self, ui: &mut Ui, error: &mut Option<String>) {
        let Some((path, body)) = &self.diff else {
            return;
        };
        let untracked = self
            .files
            .iter()
            .find(|f| &f.path == path)
            .is_some_and(|f| f.status == "??");
        let patch = self.panel.diffs.contains(path) && !untracked;
        let lines: Vec<_> = body.lines().collect();
        let dark = ui.visuals().dark_mode;
        let fill = if dark {
            C::from_rgb(33, 33, 36)
        } else {
            C::from_gray(246)
        };
        let close = Frame::new()
            .fill(fill)
            .show(ui, |ui| {
                bar(ui, 35., |ui| {
                    ui.add_space(12.);
                    let (rect, hover) = ui.allocate_exact_size(
                        vec2(
                            (ui.available_width() - if untracked { 122. } else { 36. }).max(1.),
                            30.,
                        ),
                        e::Sense::hover(),
                    );
                    chrome::text(ui, rect, path, 11.5, ui.visuals().text_color());
                    hover.on_hover_text(path);
                    if untracked {
                        ui.with_layout(e::Layout::right_to_left(e::Align::Center), |ui| {
                            ui.add_space(7.);
                            let close = icon(ui, Icon::Close, "변경 내용 닫기").clicked();
                            ui.label(
                                Text::new(format!("새 파일  +{}", lines.len()))
                                    .size(11.5)
                                    .color(if dark { MINT } else { C::from_rgb(13, 117, 77) }),
                            );
                            close
                        })
                        .inner
                    } else {
                        icon(ui, Icon::Close, "변경 내용 닫기").clicked()
                    }
                })
            })
            .inner;
        if close {
            self.close_file(&path.clone(), error);
            return;
        }
        if lines.is_empty() {
            ui.add_space(24.);
            ui.vertical_centered(|ui| {
                ui.label(Text::new("빈 파일입니다.").weak());
            });
            return;
        }
        ui.add_space(9.);
        ui.spacing_mut().scroll = e::style::ScrollStyle::solid();
        ui.spacing_mut().interact_size.y = 22.;
        let width = ui.available_width() - 12.;
        e::ScrollArea::both()
            .auto_shrink([false, false])
            .id_salt((self.repo_path(), path))
            .show_rows(ui, 22., lines.len(), |ui, rows| {
                for i in rows {
                    let added;
                    let line = if untracked {
                        added = format!("+{}", lines[i]);
                        &added
                    } else {
                        lines[i]
                    };
                    let (fg, bg) = if untracked
                        || (patch && line.starts_with('+') && !line.starts_with("+++ "))
                    {
                        (
                            if dark {
                                C::from_rgb(113, 185, 130)
                            } else {
                                C::from_rgb(23, 116, 54)
                            },
                            C::from_rgba_unmultiplied(74, 222, 128, 16),
                        )
                    } else if patch && line.starts_with('-') && !line.starts_with("--- ") {
                        (
                            if dark {
                                C::from_rgb(216, 132, 123)
                            } else {
                                C::from_rgb(176, 39, 38)
                            },
                            C::from_rgba_unmultiplied(239, 68, 68, 16),
                        )
                    } else if patch && line.starts_with("@@") {
                        (
                            if dark {
                                C::from_rgb(132, 157, 202)
                            } else {
                                C::from_rgb(47, 81, 141)
                            },
                            C::from_rgba_unmultiplied(132, 157, 202, 12),
                        )
                    } else {
                        (ui.visuals().text_color(), C::TRANSPARENT)
                    };
                    let start = ui.next_widget_position();
                    let bg_index = ui.painter().add(e::Shape::Noop);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.;
                        let (gutter, _) = ui.allocate_exact_size(vec2(38., 22.), e::Sense::hover());
                        ui.painter().text(
                            gutter.right_center() - vec2(10., 0.),
                            e::Align2::RIGHT_CENTER,
                            (i + 1).to_string(),
                            e::FontId::monospace(11.),
                            MUTED,
                        );
                        let text = ui.add(
                            e::Label::new(Text::new(line).monospace().size(12.).color(fg))
                                .extend()
                                .selectable(true),
                        );
                        let rect = e::Rect::from_min_size(
                            start,
                            vec2(width.max(text.rect.width() + 50.), 22.),
                        );
                        ui.painter()
                            .set(bg_index, e::Shape::rect_filled(rect, 0, bg));
                    });
                }
            });
    }
}
