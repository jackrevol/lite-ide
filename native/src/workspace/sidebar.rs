use super::*;
use e::{Align, Layout, Rect, Sense};
use tools::Page;

impl Workspace {
    pub(super) fn title(&mut self, ui: &mut Ui) {
        chrome::compact(ui);
        bar(ui, 42., |ui| {
            ui.add_space(if cfg!(target_os = "macos") { 96. } else { 14. });
            chrome::logo(ui);
            ui.label(Text::new("Lite IDE").strong().size(14.));
            let start = self.saved.preferences.left + 16.;
            ui.add_space((start - ui.next_widget_position().x).max(8.));
            let width =
                (ui.available_width() - if self.tools.has_update() { 430. } else { 215. }).max(30.);
            let (region, drag) = ui.allocate_exact_size(vec2(width, 40.), Sense::click_and_drag());
            self.drag_title = drag.drag_started();
            self.zoom_title = drag.double_clicked();
            if let Some(s) = self.trees.get(self.index) {
                let name = file_name(&s.tree.project);
                let w = (ui
                    .painter()
                    .layout_no_wrap(name.clone(), e::FontId::proportional(12.), MUTED)
                    .size()
                    .x
                    + 3.)
                    .min(width * 0.38);
                let mut title = region;
                title.max.x = region.left() + w;
                chrome::text(ui, title, &name, 12., MUTED);
                if width - w > 54. {
                    chrome::draw(ui, title.right_center() + vec2(11., 0.), Icon::Right, MUTED);
                    chrome::draw(
                        ui,
                        title.right_center() + vec2(33., 0.),
                        Icon::Branch,
                        MUTED,
                    );
                    let mut branch = region;
                    branch.min.x = title.right() + 48.;
                    chrome::text(ui, branch, &s.tree.branch, 12., MUTED);
                }
                drag.on_hover_text(s.tree.root.display().to_string());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(16.);
                if icon(ui, Icon::Panel, "변경 사항 표시 전환  ·  Ctrl/⌘ Shift B").clicked()
                {
                    self.saved.preferences.hide_changes ^= true;
                    self.dirty = true;
                }
                ui.add_space(9.);
                let key = if cfg!(target_os = "macos") {
                    "⌘ K"
                } else {
                    "Ctrl K"
                };
                let shortcut = ui.add(
                    e::Button::new(muted(key))
                        .frame(true)
                        .fill(chrome::surface(ui))
                        .stroke(chrome::rule(ui)),
                );
                let jump = ui.button(muted("빠른 이동"));
                if icon(ui, Icon::Search, "빠른 이동").clicked()
                    || shortcut.clicked()
                    || jump.clicked()
                {
                    self.open_page(Page::Jump, ui.ctx());
                }
                if self.tools.has_update() {
                    self.update_button(ui);
                }
            });
        });
    }
    fn bottom(&mut self, ui: &mut Ui) {
        self.quota(ui);
        ui.horizontal(|ui| {
            ui.add_space(10.);
            if icon(ui, Icon::Settings, "설정  ·  Ctrl/⌘ ,").clicked() {
                self.open_page(Page::Settings, ui.ctx());
            }
            if icon(ui, Icon::Folder, "프로젝트 열기 또는 복제").clicked() {
                self.open_page(Page::Project, ui.ctx());
            }
            ui.label(muted("Lite IDE"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(12.);
                if icon(ui, Icon::Theme, "테마 전환").clicked() {
                    self.saved.preferences.light ^= true;
                    self.dirty = true;
                }
            });
        });
        ui.add_space(8.);
    }
    pub(super) fn sidebar(&mut self, ui: &mut Ui) {
        chrome::compact(ui);
        if self.monitor.enabled {
            e::TopBottomPanel::bottom("limits")
                .frame(Frame::new())
                .show_inside(ui, |ui| self.bottom(ui));
        }
        ui.horizontal(|ui| {
            ui.add_space(9.);
            ui.label(muted("프로젝트"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(9.);
                if icon(ui, Icon::Add, "프로젝트 추가").clicked() {
                    self.open_page(Page::Project, ui.ctx());
                }
            });
        });
        if self.creating.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Worktree 생성 중");
            });
        }
        let missing = self
            .saved
            .tasks
            .iter()
            .filter(|(path, _)| {
                !self.saved.projects.contains(path)
                    && !self.trees.iter().any(|t| &t.tree.root == *path)
            })
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            e::Popup::menu(&ui.button(muted(format!("연결되지 않은 작업 {}개", missing.len()))))
                .show(|ui| {
                    ui.set_max_width(380.);
                    e::ScrollArea::vertical().max_height(260.).show(ui, |ui| {
                        for (path, task) in missing {
                            let name = if task.name.is_empty() {
                                file_name(path)
                            } else {
                                task.name.clone()
                            };
                            if ui
                                .add(e::Button::new(format!("{name} · 로컬 기록 정리")).truncate())
                                .on_hover_text(path.display().to_string())
                                .clicked()
                            {
                                self.dialog = Some(Dialog::Forget(path.clone()));
                                ui.close();
                            }
                        }
                    });
                });
        }
        if self.trees.is_empty() {
            ui.add_space(16.);
            ui.vertical_centered(|ui| {
                ui.label(muted("프로젝트를 열어\n작업을 시작하세요."));
                if ui.button("폴더 열기").clicked() {
                    self.open_page(Page::Project, ui.ctx());
                }
            });
            return;
        }
        enum Action {
            Select,
            New,
            Defaults,
            Edit,
            Remove,
            Graph,
            Start,
            Reveal,
        }
        let mut action = None;
        e::ScrollArea::vertical()
            .id_salt("projects-list")
            .show(ui, |ui| {
                let mut projects = std::collections::HashSet::new();
                for (first, t) in self.trees.iter().enumerate() {
                    let project = &t.tree.project;
                    if !projects.insert(project) {
                        continue;
                    }
                    let folded = self.folded.contains(project);
                    let index = if self.trees[self.index].tree.project == *project {
                        self.index
                    } else {
                        first
                    };
                    ui.add_space(4.);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.;
                        let (r, row) = ui.allocate_exact_size(
                            vec2((ui.available_width() - 72.).max(40.), 31.),
                            Sense::click(),
                        );
                        chrome::draw(
                            ui,
                            r.left_center() + vec2(14., 0.),
                            if folded { Icon::Right } else { Icon::Down },
                            MUTED,
                        );
                        chrome::draw(
                            ui,
                            r.left_center() + vec2(34., 0.),
                            Icon::Folder,
                            ui.visuals().text_color(),
                        );
                        chrome::text(
                            ui,
                            Rect::from_min_max(r.min + vec2(48., 0.), r.max),
                            &file_name(project),
                            13.,
                            ui.visuals().strong_text_color(),
                        );
                        if row.on_hover_text(project.display().to_string()).clicked() {
                            if ui.input(|i| {
                                i.pointer
                                    .interact_pos()
                                    .is_some_and(|p| p.x < r.left() + 24.)
                            }) {
                                if !self.folded.remove(project) {
                                    self.folded.insert(project.clone());
                                }
                            } else {
                                action = Some((index, Action::Select));
                            }
                        }
                        if icon(ui, Icon::Branch, "기준 브랜치 관리").clicked() {
                            action = Some((first, Action::Defaults));
                        }
                        if icon(ui, Icon::Graph, "Git 트리").clicked() {
                            action = Some((index, Action::Graph));
                        }
                        if icon(ui, Icon::Add, "새 작업  ·  Ctrl/⌘ N").clicked() {
                            action = Some((index, Action::New));
                        }
                    });
                    if folded {
                        continue;
                    }
                    for (i, s) in self
                        .trees
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| s.tree.project == *project)
                    {
                        if s.tree.root == s.tree.project
                            && s.task.thread.is_empty()
                            && s.terminals.is_empty()
                            && s.sessions.items.is_empty()
                            && !s.task.blocked
                        {
                            continue;
                        }
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.;
                            let (r, row) = ui.allocate_exact_size(
                                vec2(ui.available_width() - 24., 43.),
                                Sense::click(),
                            );
                            let active = i == self.index;
                            if active || row.hovered() {
                                ui.painter().rect_filled(r, 5, chrome::selected(ui));
                            }
                            if active {
                                ui.painter().rect_filled(
                                    Rect::from_center_size(
                                        r.left_center() + vec2(1., 0.),
                                        vec2(2., 27.),
                                    ),
                                    1,
                                    chrome::ACCENT,
                                );
                            }
                            let status = s.status(Kind::Codex);
                            chrome::indicator(ui, r.left_center() + vec2(26., 0.), status);
                            let label = if s.task.name.is_empty() {
                                file_name(&s.tree.root)
                            } else {
                                s.task.name.clone()
                            };
                            let mut area = r;
                            area.min.x += 42.;
                            area.max.x -= 7.;
                            chrome::text(
                                ui,
                                area.translate(vec2(0., -9.)),
                                &label,
                                12.5,
                                if active {
                                    ui.visuals().text_color()
                                } else {
                                    MUTED
                                },
                            );
                            chrome::text(
                                ui,
                                area.translate(vec2(0., 8.)),
                                &s.tree.branch,
                                11.,
                                if active {
                                    ui.visuals().text_color()
                                } else {
                                    MUTED
                                },
                            );
                            let row = row.on_hover_text(format!(
                                "{} · {}",
                                s.tree.root.display(),
                                status.label()
                            ));
                            if row.clicked() {
                                action = Some((i, Action::Select));
                            }
                            let mut menu = |ui: &mut Ui| {
                                if ui.button("이름 변경 및 작업 설정").clicked() {
                                    action = Some((i, Action::Edit));
                                    ui.close();
                                }
                                if ui.button("폴더 위치 보기").clicked() {
                                    action = Some((i, Action::Reveal));
                                    ui.close();
                                }
                                if !s.task.startup.is_empty()
                                    && ui.button("Startup 다시 실행").clicked()
                                {
                                    action = Some((i, Action::Start));
                                    ui.close();
                                }
                                if s.tree.root != s.tree.project && ui.button("작업 삭제").clicked()
                                {
                                    action = Some((i, Action::Remove));
                                    ui.close();
                                }
                            };
                            row.context_menu(&mut menu);
                            e::Popup::menu(&icon(ui, Icon::More, "작업 메뉴")).show(menu);
                        });
                    }
                }
            });
        if let Some((i, act)) = action {
            if matches!(act, Action::Defaults) {
                self.open_page(Page::Settings, ui.ctx());
                self.tools.settings_tab = 2;
                let t = &self.trees[i];
                self.tools.project_form = Some((t.tree.project.clone(), t.task.clone()));
                return;
            }
            if matches!(act, Action::Select) {
                if let Err(err) = self.select_task(i, ui.ctx()) {
                    self.error = Some(err.to_string());
                }
                return;
            }
            if i != self.index
                && let Err(err) = self.select(i)
            {
                self.error = Some(err.to_string());
                return;
            }
            let s = &self.trees[i];
            match act {
                Action::Select | Action::Defaults => {}
                Action::New => self.begin_creation(),
                Action::Edit => self.dialog = Some(Dialog::Edit(s.task.clone())),
                Action::Graph => self.open_page(Page::Graph, ui.ctx()),
                Action::Remove => match git::registered(&s.tree) {
                    Ok(false) => self.dialog = Some(Dialog::Forget(s.tree.root.clone())),
                    Err(e) => self.error = Some(e.to_string()),
                    Ok(true) => match git::changes(&s.tree.root) {
                        Ok(changes) => {
                            self.dialog = Some(Dialog::Remove {
                                root: s.tree.root.clone(),
                                branch: s.tree.branch.clone(),
                                discard: false,
                                changes: changes.len(),
                            })
                        }
                        Err(e) => self.error = Some(e.to_string()),
                    },
                },
                Action::Start => {
                    self.error = self.start_script(ui.ctx()).err().map(|e| e.to_string())
                }
                Action::Reveal => {
                    self.error = crate::desktop::open(&s.tree.root, ".", true)
                        .err()
                        .map(|e| e.to_string())
                }
            }
        }
    }
}
