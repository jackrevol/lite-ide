use super::*;

#[derive(Default)]
pub(super) struct Ignored {
    expanded: bool,
    header: e::Pos2,
    first: Option<e::Pos2>,
    dir: PathBuf,
    entries: Vec<(PathBuf, bool)>,
    visible: Vec<usize>,
    query: String,
    pending: Option<jobs::Job<Vec<(PathBuf, bool)>>>,
    failed: bool,
}

impl Ignored {
    fn reload(&mut self, root: &Path, ctx: &e::Context) {
        let base = root.to_owned();
        let dir = base.join(&self.dir);
        self.failed = false;
        self.pending = Some(jobs::Job::run(ctx, move || git::ignored(&base, &dir)));
    }

    fn filter(&mut self) {
        let query = self.query.trim().to_lowercase();
        self.visible.clear();
        for (index, (path, _)) in self.entries.iter().enumerate() {
            if query.is_empty() || file_name(path).to_lowercase().contains(&query) {
                self.visible.push(index);
            }
        }
    }

    fn navigate(&mut self, dir: PathBuf, root: &Path, ctx: &e::Context) {
        self.dir = dir;
        self.first = None;
        self.entries.clear();
        self.visible.clear();
        self.query.clear();
        self.reload(root, ctx);
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut Ui,
        root: &Path,
        selected: Option<&str>,
        error: &mut Option<String>,
    ) -> Option<String> {
        if let Some(result) = self.pending.as_ref().and_then(jobs::Job::poll) {
            self.pending = None;
            match result {
                Ok(entries) => {
                    self.entries = entries;
                    self.filter();
                }
                Err(err) => {
                    self.failed = true;
                    *error = Some(err.to_string());
                }
            }
        }
        let nested = !self.dir.as_os_str().is_empty();
        let height = if self.expanded {
            // Keep search and navigation still while filtering. Only the rows scroll.
            let budget = (ui.available_height() * 0.44).clamp(140., 260.);
            let controls = if nested { 103. } else { 78. };
            let rows = ((budget - controls) / 27.).floor().max(1.) as usize;
            controls + 27. * self.entries.len().clamp(1, rows) as f32
        } else {
            34.
        };
        e::TopBottomPanel::bottom(ui.id().with(("ignored", root)))
            .frame(Frame::NONE)
            .exact_height(height)
            .show_inside(ui, |ui| {
                let weak = ui.visuals().weak_text_color();
                let expanded = self.expanded;
                self.first = None;
                ui.add_space(3.);
                ui.horizontal(|ui| {
                    ui.add_space(2.);
                    let width = ui.available_width() - if expanded { 34. } else { 6. };
                    let (r, row) = ui.allocate_exact_size(vec2(width, 28.), e::Sense::click());
                    self.header = r.center();
                    chrome::highlight(ui, r.shrink2(vec2(0., 1.)), false, row.hovered());
                    let origin = r.left_center();
                    chrome::draw(
                        ui,
                        origin + vec2(10., 0.),
                        if expanded { Icon::Down } else { Icon::Right },
                        weak,
                    );
                    chrome::draw(ui, origin + vec2(29., 0.), Icon::Folder, weak);
                    let mut label = r;
                    label.min.x += 43.;
                    let tint = if expanded || row.hovered() {
                        ui.visuals().text_color()
                    } else {
                        weak
                    };
                    if expanded && self.pending.is_none() && !self.failed {
                        let count = ui.painter().text(
                            r.right_center() - vec2(7., 0.),
                            e::Align2::RIGHT_CENTER,
                            self.visible.len(),
                            e::FontId::proportional(11.),
                            weak,
                        );
                        label.max.x = count.left() - 5.;
                    }
                    chrome::text(ui, label, "무시된 파일·폴더", 12., tint);
                    if row.on_hover_cursor(e::CursorIcon::PointingHand).clicked() {
                        self.expanded = !expanded;
                        if self.expanded && self.pending.is_none() {
                            self.reload(root, ui.ctx());
                        }
                        ui.ctx().request_repaint();
                    }
                    if expanded
                        && icon(ui, Icon::Refresh, "무시된 항목 새로고침").clicked()
                        && self.pending.is_none()
                    {
                        self.reload(root, ui.ctx());
                    }
                });
                if !expanded {
                    return None;
                }
                if nested {
                    let (rect, back) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 25.), e::Sense::click());
                    let r = rect.shrink2(vec2(6., 1.));
                    chrome::highlight(ui, r, false, back.hovered());
                    chrome::draw(ui, r.left_center() + vec2(15., 0.), Icon::Up, weak);
                    let mut label = r;
                    label.min.x += 29.;
                    chrome::text(ui, label, &self.dir.to_string_lossy(), 11.5, weak);
                    if back
                        .on_hover_text(format!("상위 폴더로 이동\n{}", self.dir.display()))
                        .clicked()
                    {
                        self.navigate(
                            self.dir.parent().unwrap_or(Path::new("")).to_owned(),
                            root,
                            ui.ctx(),
                        );
                    }
                }
                let changed = search(ui, &mut self.query, "현재 폴더에서 검색");
                if changed {
                    self.filter();
                }
                if self.visible.is_empty() {
                    let message = if self.pending.is_some() {
                        "파일 확인 중"
                    } else if self.failed {
                        "폴더를 읽을 수 없습니다."
                    } else if self.entries.is_empty() {
                        "무시된 항목이 없습니다."
                    } else {
                        "일치하는 항목이 없습니다."
                    };
                    ui.centered_and_justified(|ui| {
                        ui.label(Text::new(message).weak());
                    });
                    return None;
                }
                let mut target = None;
                let mut area = e::ScrollArea::vertical()
                    .id_salt(("ignored-list", &self.dir))
                    .auto_shrink([false, false]);
                if changed {
                    area = area.vertical_scroll_offset(0.);
                }
                area.show_rows(ui, 27., self.visible.len(), |ui, rows| {
                    for index in rows {
                        let (path, folder) = &self.entries[self.visible[index]];
                        let (rect, row) = ui.allocate_exact_size(
                            vec2(ui.available_width(), 27.),
                            e::Sense::click(),
                        );
                        if index == 0 {
                            self.first = Some(rect.center());
                        }
                        let r = rect.shrink2(vec2(6., 1.));
                        chrome::highlight(
                            ui,
                            r,
                            selected.is_some_and(|p| Path::new(p) == path),
                            row.hovered(),
                        );
                        let mut label = r;
                        label.min.x += 29.;
                        label.max.x -= 28.;
                        chrome::draw(
                            ui,
                            r.left_center() + vec2(15., 0.),
                            if *folder { Icon::Folder } else { Icon::File },
                            weak,
                        );
                        if *folder {
                            chrome::text(
                                ui,
                                label,
                                &file_name(path),
                                12.,
                                ui.visuals().text_color(),
                            );
                            chrome::draw(ui, r.right_center() - vec2(12., 0.), Icon::Right, weak);
                        } else {
                            file_label(ui, label, &file_name(path));
                            file_menu(&row, root, &path.to_string_lossy(), error);
                        }
                        if row.on_hover_text(path.display().to_string()).clicked() {
                            target = Some((path.clone(), *folder));
                        }
                    }
                });
                match target {
                    Some((path, true)) => {
                        self.navigate(path, root, ui.ctx());
                        None
                    }
                    Some((path, false)) => Some(path.to_string_lossy().into_owned()),
                    None => None,
                }
            })
            .inner
    }
}

impl Workspace {
    pub fn ignored_fixture(&self) -> (e::Pos2, Option<e::Pos2>, bool) {
        let panel = &self.trees[self.index].view.ignored;
        (panel.header, panel.first, !panel.dir.as_os_str().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_beyond_first_page_without_matching_the_parent_directory() {
        let mut panel = Ignored {
            entries: (0..350)
                .map(|i| (PathBuf::from(format!("cache/파일-{i}.log")), false))
                .collect(),
            query: "파일-340.LOG".into(),
            ..Default::default()
        };
        panel.filter();
        assert_eq!(panel.visible, [340]);
        panel.query = "cache".into();
        panel.filter();
        assert!(panel.visible.is_empty());
        panel.query.clear();
        panel.filter();
        assert_eq!(panel.visible.len(), 350);
    }
}
