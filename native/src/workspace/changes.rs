use super::*;
use std::collections::HashSet;

#[derive(Default)]
struct Filters {
    search: String,
    expanded: HashSet<String>,
}

enum Row {
    Folder {
        path: String,
        depth: usize,
        count: usize,
        expanded: bool,
        lazy: bool,
    },
    File {
        index: usize,
        depth: usize,
    },
}

#[derive(Default)]
pub(super) struct View {
    pub branch: Option<String>,
    pub counts: HashMap<PathBuf, usize>,
    pending: Option<mpsc::Receiver<(PathBuf, usize)>>,
    saved: HashMap<PathBuf, Filters>,
    filter: Filters,
    rows: Vec<Row>,
    matches: usize,
    ignored_folder: Option<e::Pos2>,
    ignored_child: Option<e::Pos2>,
}

impl View {
    pub fn expanded(&self) -> HashSet<String> {
        let expanded = &self.filter.expanded;
        expanded
            .iter()
            .filter(|dir| {
                !self.filter.search.is_empty()
                    || dir
                        .match_indices('/')
                        .all(|(end, _)| expanded.contains(&dir[..end]))
            })
            .cloned()
            .collect()
    }

    fn toggle(&mut self, path: String, lazy: bool) -> bool {
        if self.filter.expanded.remove(&path) {
            return false;
        }
        // 검색으로 드러난 상위 폴더와 다시 펼친 하위 폴더도 함께 반영합니다.
        let reload = lazy
            || self.filter.expanded.iter().any(|child| {
                child
                    .strip_prefix(&path)
                    .is_some_and(|tail| tail.starts_with('/'))
            });
        self.filter.expanded.insert(path);
        reload
    }

    pub fn switch(&mut self, previous: PathBuf, next: &Path) {
        self.saved
            .insert(previous, std::mem::take(&mut self.filter));
        self.filter = self.saved.remove(next).unwrap_or_default();
        self.branch = None;
        self.rows.clear();
        self.matches = 0;
    }

    pub fn retain(&mut self, repos: &[PathBuf]) {
        self.pending = None;
        self.saved.retain(|path, _| repos.contains(path));
        self.counts.retain(|path, _| repos.contains(path));
    }

    pub fn clear_counts(&mut self) {
        self.pending = None;
        self.counts.clear();
    }

    // 선택하지 않은 저장소의 건수는 탐색, 작업 전환, 작업 완료 시에만 갱신합니다.
    pub fn scan_counts(&mut self, ctx: &e::Context, repos: &[PathBuf], active: usize) {
        if repos.len() < 2 {
            return;
        }
        let mut others = repos.to_vec();
        others.remove(active);
        self.counts.retain(|p, _| p == &repos[active]);
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for path in others {
                if let Ok(count) = git::change_count(&path) {
                    if tx.send((path, count)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            }
        });
    }

    pub fn poll_counts(&mut self) {
        if let Some(rx) = &self.pending {
            loop {
                match rx.try_recv() {
                    Ok((path, count)) => {
                        self.counts.entry(path).or_insert(count);
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.pending = None;
                        break;
                    }
                }
            }
        }
    }

    pub fn rebuild(&mut self, files: &[Change]) {
        self.rows.clear();
        self.matches = 0;
        let query = self.filter.search.to_lowercase();
        let mut stack: Vec<usize> = Vec::new();
        for (index, file) in files.iter().enumerate() {
            if !query.is_empty() && !file.path.to_lowercase().contains(&query) {
                continue;
            }
            self.matches += 1;
            let mut depth = 0;
            let mut visible = true;
            let path = if file.ignored() {
                &file.path
            } else {
                file.path.trim_end_matches('/')
            };
            for (end, _) in path.match_indices('/') {
                let lazy = end + 1 == path.len();
                let prefix = &file.path[..end];
                if !stack.get(depth).is_some_and(
                    |&i| matches!(&self.rows[i], Row::Folder {path, ..} if path == prefix),
                ) {
                    stack.truncate(depth);
                    stack.push(self.rows.len());
                    self.rows.push(Row::Folder {
                        path: prefix.to_owned(),
                        depth,
                        count: 0,
                        lazy,
                        expanded: (!query.is_empty() && !lazy)
                            || self.filter.expanded.contains(prefix),
                    });
                }
                if let Row::Folder {
                    count, expanded, ..
                } = &mut self.rows[stack[depth]]
                {
                    *count += usize::from(!file.ignored());
                    if !*expanded {
                        visible = false;
                        break;
                    }
                }
                depth += 1;
            }
            if visible && !path.ends_with('/') {
                self.rows.push(Row::File { index, depth });
            }
        }
    }
}

struct DragRepo(PathBuf);

enum RepoAction {
    Select(usize),
    Move(PathBuf, PathBuf),
}

fn repo_sense(index: usize) -> e::Sense {
    if index == 0 {
        e::Sense::click()
    } else {
        e::Sense::click_and_drag()
    }
}

fn repo_drag(
    ui: &Ui,
    response: &e::Response,
    state: &TreeState,
    index: usize,
    vertical: bool,
) -> Option<RepoAction> {
    if index == 0 || state.repos.len() < 3 {
        return None;
    }
    let path = &state.repos[index];
    if response.drag_started_by(e::PointerButton::Primary) {
        response.dnd_set_drag_payload(DragRepo(path.clone()));
    }
    if response.dragged() {
        ui.ctx().set_cursor_icon(e::CursorIcon::Grabbing);
    }
    let source = response.dnd_hover_payload::<DragRepo>()?;
    let from = state.repos.iter().position(|p| *p == source.0)?;
    if from == index {
        return None;
    }
    let rect = response.rect;
    let stroke = e::Stroke::new(2_f32, chrome::ACCENT);
    if vertical {
        ui.painter().hline(
            rect.x_range(),
            if from < index {
                rect.bottom()
            } else {
                rect.top()
            },
            stroke,
        );
    } else {
        ui.painter().vline(
            if from < index {
                rect.right()
            } else {
                rect.left()
            },
            rect.y_range(),
            stroke,
        );
    }
    response
        .dnd_release_payload::<DragRepo>()
        .map(|drag| RepoAction::Move(drag.0.clone(), path.clone()))
}

fn repo_tabs(ui: &mut Ui, state: &TreeState) -> Option<RepoAction> {
    let mut action = None;
    if state.repos.len() < 2 {
        return None;
    }
    bar(ui, 35., |ui| {
        ui.add_space(5.);
        // Keep whole tabs and their hover frames in view, including at the minimum panel width.
        let width = ui.available_width() - 33.;
        let slots = (1 + ((width - 80.) / 68.) as usize).clamp(2, state.repos.len());
        let start = (state.repo + 2)
            .saturating_sub(slots)
            .clamp(1, state.repos.len() + 1 - slots);
        let main_width = 80.;
        let other_width = (width - main_width) / (slots - 1) as f32 - ui.spacing().item_spacing.x;
        for i in std::iter::once(0).chain(start..start + slots - 1) {
            let path = &state.repos[i];
            let (name, width) = if i == 0 {
                ("메인 레포".to_owned(), main_width)
            } else {
                (file_name(path), other_width)
            };
            let tab = chrome::repo_tab(
                ui,
                &name,
                state.repo == i,
                state.view.counts.get(path).copied(),
                width,
                repo_sense(i),
            )
            .on_hover_text(path.display().to_string());
            if let Some(drag) = repo_drag(ui, &tab, state, i, false) {
                action = Some(drag);
            } else if tab.clicked() {
                action = Some(RepoAction::Select(i));
            }
        }
        e::Popup::menu(&icon(ui, Icon::Down, "전체 저장소")).show(|ui| {
            chrome::compact(ui);
            ui.set_width(265.);
            if state.repos.len() > 2 {
                ui.label(muted("서브레포를 드래그해 순서 변경"));
                ui.separator();
            }
            e::ScrollArea::vertical().max_height(300.).show(ui, |ui| {
                for (i, path) in state.repos.iter().enumerate() {
                    let name = if i == 0 {
                        "메인 레포".into()
                    } else {
                        path.strip_prefix(&state.tree.root)
                            .unwrap_or(path)
                            .to_string_lossy()
                    };
                    let count = state
                        .view
                        .counts
                        .get(path)
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "–".into());
                    let (r, row) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 29.), repo_sense(i));
                    chrome::highlight(ui, r, i == state.repo, row.hovered() || row.dragged());
                    let mut label = r;
                    if i > 0 && state.repos.len() > 2 {
                        for x in [9., 13.] {
                            for y in [-4., 0., 4.] {
                                ui.painter().circle_filled(
                                    r.left_center() + vec2(x, y),
                                    1.,
                                    ui.visuals().weak_text_color(),
                                );
                            }
                        }
                    }
                    label.min.x += if state.repos.len() > 2 { 23. } else { 11. };
                    label.max.x -= 48.;
                    chrome::text(ui, label, &name, 12., ui.visuals().text_color());
                    ui.painter().text(
                        r.right_center() - vec2(10., 0.),
                        e::Align2::RIGHT_CENTER,
                        count,
                        e::FontId::proportional(11.5),
                        ui.visuals().weak_text_color(),
                    );
                    if let Some(drag) = repo_drag(ui, &row, state, i, true) {
                        action = Some(drag);
                    } else if row.on_hover_text(path.display().to_string()).clicked() {
                        action = Some(RepoAction::Select(i));
                        ui.close();
                    }
                }
            });
        });
    });
    action
}

fn search(ui: &mut Ui, query: &mut String, hint: &str) -> bool {
    let mut changed = false;
    Frame::new()
        .inner_margin(e::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            Frame::new()
                .corner_radius(5)
                .stroke(chrome::rule(ui))
                .inner_margin(e::Margin::symmetric(5, 1))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_min_width(ui.available_width());
                        place_icon(ui, Icon::Search);
                        let width = ui.available_width() - 29.;
                        let input = editor::line(ui, ("file-search", hint), query, |edit| {
                            edit.frame(false).hint_text(hint).desired_width(width)
                        });
                        changed = input.changed();
                        if !query.is_empty()
                            && (input.lost_focus() && ui.input(|i| i.key_pressed(e::Key::Escape))
                                || icon(ui, Icon::Close, "검색어 지우기").clicked())
                        {
                            query.clear();
                            changed = true;
                        }
                    });
                });
        });
    changed
}

fn file_label(ui: &Ui, mut rect: e::Rect, label: &str, color: C) {
    let font = e::FontId::proportional(12.);
    let width = |s: &str| {
        ui.painter()
            .layout_no_wrap(s.into(), font.clone(), color)
            .size()
            .x
    };
    if width(label) > rect.width()
        && let Some((stem, ext)) = label.rsplit_once('.')
        && !stem.is_empty()
        && !ext.is_empty()
    {
        let tail = stem
            .char_indices()
            .rev()
            .nth(2)
            .map_or(stem.len(), |(i, _)| i);
        let suffix = &label[tail..];
        let suffix_width = width(suffix);
        if suffix_width + 35. < rect.width() {
            let mut job = e::text::LayoutJob::simple_singleline(stem.into(), font, color);
            job.wrap = e::text::TextWrapping::truncate_at_width(rect.width() - suffix_width);
            let line = ui.painter().layout_job(job);
            let origin = rect.left_center() - vec2(0., line.size().y / 2.);
            rect.min.x += line.size().x;
            ui.painter().galley(origin, line, color);
            chrome::text(ui, rect, suffix, 12., color);
            return;
        }
    }
    chrome::text(ui, rect, label, 12., color);
}

fn file_menu(row: &e::Response, root: &Path, path: &str, error: &mut Option<String>) {
    row.context_menu(|ui| {
        for (label, reveal) in [("기본 앱으로 열기", false), ("폴더에서 보기", true)] {
            if ui.button(label).clicked() {
                *error = crate::desktop::open(root, path, reveal)
                    .err()
                    .map(|e| e.to_string());
                ui.close();
            }
        }
        if ui.button("경로 복사").clicked() {
            ui.ctx().copy_text(root.join(path).display().to_string());
            ui.close();
        }
    });
}

fn status_label(status: &str, dark: bool) -> (&str, &'static str, C) {
    let added = if dark { MINT } else { C::from_rgb(13, 117, 77) };
    let removed = if dark { RED } else { C::from_rgb(182, 42, 49) };
    let modified = if dark {
        C::from_rgb(249, 196, 123)
    } else {
        C::from_rgb(145, 88, 9)
    };
    match status {
        "!!" => (
            "!!",
            "Git에서 무시된 항목",
            if dark {
                C::from_rgb(144, 158, 181)
            } else {
                C::from_rgb(93, 110, 136)
            },
        ),
        "??" => ("U", "추적되지 않은 파일", added),
        "A" => ("A", "추가됨", added),
        "D" => ("D", "삭제됨", removed),
        "M" | "MM" => (status, "수정됨", modified),
        "AA" | "DD" | "AU" | "UA" | "DU" | "UD" | "UU" => (status, "병합 충돌", removed),
        _ => (status, "변경됨", modified),
    }
}

impl Workspace {
    pub fn ignored_fixture(&self) -> (Option<e::Pos2>, Option<e::Pos2>, bool) {
        let view = &self.trees[self.index].view;
        (
            view.ignored_folder,
            view.ignored_child,
            view.filter.expanded.contains("build"),
        )
    }

    pub(super) fn changes(&mut self, ui: &mut Ui) {
        chrome::compact(ui);
        let mut refresh = false;
        e::TopBottomPanel::bottom("connection")
            .frame(Frame::new().inner_margin(e::Margin::symmetric(10, 4)))
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    let account = self.monitor.account_status();
                    let (r, _) = ui.allocate_exact_size(vec2(9., 10.), e::Sense::hover());
                    ui.painter().circle_filled(
                        r.center(),
                        2.8,
                        if account == Status::Connected {
                            MINT
                        } else {
                            MUTED
                        },
                    );
                    ui.label(muted(match account {
                        Status::Connected => "Codex 계정 연결됨",
                        Status::Connecting => "Codex 계정 연결 중",
                        _ => "Codex 계정 확인 필요",
                    }));
                    ui.with_layout(e::Layout::right_to_left(e::Align::Center), |ui| {
                        refresh = icon(ui, Icon::Refresh, "Codex 다시 연결").clicked();
                    });
                });
            });
        if refresh {
            self.monitor.reconnect();
            ui.ctx().request_repaint();
        }
        let count = self.trees.get(self.index).and_then(|state| {
            state
                .repos
                .iter()
                .map(|p| state.view.counts.get(p).copied())
                .sum::<Option<usize>>()
        });
        bar(ui, 37., |ui| {
            ui.add_space(9.);
            place_icon(ui, Icon::File);
            ui.label("변경 사항");
            if let Some(count) = count {
                chrome::badge(ui, count);
            }
            ui.with_layout(e::Layout::right_to_left(e::Align::Center), |ui| {
                ui.add_space(9.);
                if icon(
                    ui,
                    Icon::Refresh,
                    "변경 사항 새로고침 및 서브레포 다시 탐색",
                )
                .clicked()
                    && let Some(state) = self.trees.get_mut(self.index)
                {
                    state.invalidate_repos();
                    ui.ctx().request_repaint();
                }
            });
        });
        let Some(state) = self.trees.get_mut(self.index) else {
            return;
        };
        // 탭과 파일 목록 위에 스크롤바가 겹치지 않도록 각각 공간을 둡니다.
        ui.spacing_mut().scroll = e::style::ScrollStyle {
            bar_width: 5.,
            bar_inner_margin: 2.,
            bar_outer_margin: 1.,
            ..e::style::ScrollStyle::solid()
        };
        match repo_tabs(ui, state) {
            Some(RepoAction::Select(repo)) if repo != state.repo => {
                state.switch_repo(repo);
                state.refresh(ui.ctx());
            }
            Some(RepoAction::Move(from, to)) => {
                self.move_repo(&from, &to);
                ui.ctx().request_repaint();
            }
            _ => {}
        }
        let state = &mut self.trees[self.index];
        let root = state.repo_path().to_owned();
        ui.push_id(&root, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(9.);
                place_icon(ui, Icon::Branch);
                let branch = if state.repo == 0 {
                    &state.tree.branch
                } else {
                    state.view.branch.as_deref().unwrap_or("–")
                };
                let (r, hover) = ui.allocate_exact_size(
                    vec2((ui.available_width() - 80.).max(30.), 27.),
                    e::Sense::hover(),
                );
                chrome::text(ui, r, branch, 11.5, ui.visuals().weak_text_color());
                hover.on_hover_text(branch);
                ui.with_layout(e::Layout::right_to_left(e::Align::Center), |ui| {
                    ui.add_space(9.);
                    if !state.view.filter.search.is_empty() {
                        ui.label(
                            Text::new(format!("{}개 일치", state.view.matches))
                                .weak()
                                .size(11.),
                        );
                    } else if state.repos.len() > 1
                        && let Some(n) = state.view.counts.get(&root)
                    {
                        ui.label(Text::new(format!("{n}개 파일")).weak().size(11.));
                    }
                });
            });
            if search(ui, &mut state.view.filter.search, "파일 검색") {
                state.view.rebuild(&state.files);
            }
        });
        let mut open = None;
        state.view.ignored_folder = None;
        state.view.ignored_child = None;
        let (ignored_label, ignored_hint, ignored_color) =
            status_label("!!", ui.visuals().dark_mode);
        self.diff_button = None;
        self.second_file = None;
        let mut toggle = None;
        let filtered = !state.view.filter.search.is_empty();
        if state.view.rows.is_empty() {
            let (glyph, message) =
                if state.files.is_empty() && state.changes.is_some() && state.view.branch.is_none()
                {
                    (Icon::Refresh, "변경 사항 확인 중")
                } else if filtered {
                    (Icon::Search, "일치하는 파일이 없습니다.")
                } else {
                    (Icon::Check, "검토할 변경이 없습니다.")
                };
            ui.add_space((ui.available_height() * 0.39).max(0.));
            ui.vertical_centered(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(20., 30.), e::Sense::hover());
                chrome::draw(ui, rect.center(), glyph, ui.visuals().weak_text_color());
                ui.label(Text::new(message).weak());
            });
            return;
        }
        ui.add_space(4.);
        e::ScrollArea::vertical()
            .id_salt(("change-list", &root, filtered))
            .auto_shrink([false, false])
            .show_rows(ui, 27., state.view.rows.len(), |ui, rows| {
                for index in rows {
                    let item = &state.view.rows[index];
                    let (rect, row) = ui.allocate_exact_size(
                        vec2(ui.available_width().max(30.), 27.),
                        if filtered && matches!(item, Row::Folder { lazy: false, .. }) {
                            e::Sense::hover()
                        } else {
                            e::Sense::click()
                        },
                    );
                    let rect = rect.shrink2(vec2(6., 1.));
                    let weak = ui.visuals().weak_text_color();
                    let indent = |depth: usize| (depth as f32 * 13.).min(rect.width() * 0.32);
                    let (i, depth) = match item {
                        Row::Folder {
                            path,
                            depth,
                            count,
                            expanded,
                            lazy,
                        } => {
                            let ignored = *count == 0;
                            let tint = if ignored { ignored_color } else { weak };
                            chrome::highlight(
                                ui,
                                rect,
                                false,
                                row.hovered() && (!filtered || *lazy),
                            );
                            let origin = rect.left_center() + vec2(10. + indent(*depth), 0.);
                            chrome::draw(
                                ui,
                                origin,
                                if *expanded { Icon::Down } else { Icon::Right },
                                tint,
                            );
                            chrome::draw(ui, origin + vec2(18., 0.), Icon::Folder, tint);
                            let mut name = rect;
                            name.min.x = origin.x + 32.;
                            name.max.x -= 43.;
                            chrome::text(
                                ui,
                                name,
                                path.rsplit('/').next().unwrap_or(path),
                                12.,
                                if ignored {
                                    tint
                                } else {
                                    ui.visuals().text_color()
                                },
                            );
                            ui.painter().text(
                                rect.right_center() - vec2(8., 0.),
                                e::Align2::RIGHT_CENTER,
                                if ignored {
                                    ignored_label.to_owned()
                                } else {
                                    count.to_string()
                                },
                                e::FontId::monospace(11.5),
                                tint,
                            );
                            if self.fixture_dir.is_some() && path == "build" && *lazy {
                                state.view.ignored_folder = Some(row.rect.center());
                            }
                            let row = row.on_hover_ui(|ui| {
                                ui.label(path);
                                if ignored {
                                    ui.label(Text::new(ignored_hint).color(tint));
                                }
                            });
                            if row.clicked() && (!filtered || *lazy) {
                                toggle = Some((path.clone(), *lazy));
                            }
                            continue;
                        }
                        Row::File { index, depth } => (*index, *depth),
                    };
                    let file = &state.files[i];
                    let selected = state.tab == Tab::Diff
                        && state.diff.as_ref().is_some_and(|(p, _)| p == &file.path);
                    chrome::highlight(ui, rect, selected, row.hovered());
                    let (status, description, color) =
                        status_label(&file.status, ui.visuals().dark_mode);
                    let start = rect.left_center() + vec2(15. + indent(depth), 0.);
                    chrome::draw(
                        ui,
                        start,
                        Icon::File,
                        if file.ignored() { color } else { weak },
                    );
                    let mut name = rect;
                    name.min.x = start.x + 14.;
                    name.max.x -= 29.;
                    file_label(
                        ui,
                        name,
                        &file_name(Path::new(&file.path)),
                        if file.ignored() {
                            color
                        } else {
                            ui.visuals().text_color()
                        },
                    );
                    ui.painter().text(
                        rect.right_center() - vec2(8., 0.),
                        e::Align2::RIGHT_CENTER,
                        status,
                        e::FontId::monospace(11.5),
                        color,
                    );
                    let row = row.on_hover_ui(|ui| {
                        ui.label(&file.path);
                        ui.label(Text::new(description).color(color));
                    });
                    if file.ignored() {
                        if self.fixture_dir.is_some() && file.path.starts_with("build/") {
                            state.view.ignored_child = Some(row.rect.center());
                        }
                    } else if self.diff_button.is_none() {
                        self.diff_button = Some(row.rect.center());
                    } else if self.fixture_dir.is_some() {
                        self.second_file.get_or_insert(row.rect.center());
                    }
                    file_menu(&row, &root, &file.path, &mut self.error);
                    if row.clicked() {
                        open = Some(i)
                    }
                }
            });
        if let Some((path, lazy)) = toggle {
            let reload = state.view.toggle(path, lazy);
            state.view.rebuild(&state.files);
            if reload {
                state.changes = None;
                state.refresh(ui.ctx());
            }
            ui.ctx().request_repaint();
        }
        if let Some(i) = open {
            self.error = state.open_file(i).err().map(|e| e.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn mixed_folders_share_rows_and_only_count_changes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        jobs::output(jobs::command("git").current_dir(&root).arg("init"))?;
        fs::create_dir_all(root.join(".git/info"))?;
        fs::write(root.join(".git/info/exclude"), "build/\n*.log\n")?;
        fs::create_dir_all(root.join("src/build/sub"))?;
        fs::write(root.join("src/build/sub/report.txt"), "report")?;
        fs::write(root.join("src/app.rs"), "fn main() {}")?;
        fs::write(root.join("src/output.log"), "log")?;
        let mut view = View::default();
        let read = |v: &View| Changes::read(&root, None, v.expanded());
        let initial = read(&view)?;
        assert_eq!(git::change_count(&root)?, 1);
        assert_eq!(initial.files.len(), 3);
        view.rebuild(&initial.files);
        assert!(matches!(
            view.rows[..],
            [Row::Folder {
                count: 1,
                expanded: false,
                ..
            }]
        ));
        assert!(!view.toggle("src".into(), false));
        view.rebuild(&initial.files);
        assert!(matches!(
            view.rows[..],
            [
                Row::Folder { count: 1, .. },
                Row::File { depth: 1, .. },
                Row::Folder {
                    count: 0,
                    lazy: true,
                    expanded: false,
                    ..
                },
                Row::File { depth: 1, .. },
            ]
        ));
        assert!(view.toggle("src/build".into(), true));
        let children = read(&view)?;
        assert_eq!(children.files.len(), 4);
        assert!(
            children
                .files
                .iter()
                .any(|f| f.ignored() && f.path == "src/build/sub/")
        );
        assert!(view.toggle("src/build/sub".into(), true));
        let loaded = read(&view)?;
        view.filter.search = "REPORT".into();
        view.rebuild(&loaded.files);
        assert_eq!(view.matches, 1);
        let Some(Row::File { index, depth: 3 }) = view.rows.last() else {
            anyhow::bail!("무시 파일 검색 실패");
        };
        assert_eq!(git::preview(&root, &loaded.files[*index])?, "report");
        view.filter.search.clear();
        assert!(!view.toggle("src".into(), false));
        assert_eq!(read(&view)?.files.len(), 3);
        assert!(view.toggle("src".into(), false));
        assert_eq!(read(&view)?.files.len(), 5);
        Ok(())
    }

    #[test]
    fn filter_reveals_nested_matches_without_losing_repo_folds() {
        let mut view = View::default();
        let files = ["src/a", "src/b/가.rs", "src/b/나.rs", "src-other/x"].map(|path| Change {
            path: path.into(),
            status: "M".into(),
        });

        view.rebuild(&files);
        assert!(matches!(
            view.rows[0],
            Row::Folder {
                count: 3,
                expanded: false,
                ..
            }
        ));
        assert_eq!(view.rows.len(), 2);
        view.filter.expanded.insert("src".into());
        view.filter.search = "B/가".into();
        view.rebuild(&files);
        assert_eq!(view.matches, 1);
        assert!(matches!(
            view.rows[..],
            [
                Row::Folder { count: 1, .. },
                Row::Folder { count: 1, .. },
                Row::File { index: 1, depth: 2 }
            ]
        ));
        view.switch("main".into(), Path::new("api"));
        view.rebuild(&files);
        assert_eq!(view.matches, 4);
        assert!(matches!(
            view.rows[0],
            Row::Folder {
                expanded: false,
                ..
            }
        ));
        view.switch("api".into(), Path::new("main"));
        assert_eq!(view.filter.search, "B/가");
        assert!(view.filter.expanded.contains("src"));
        view.filter.search = "검색 결과 없음".into();
        view.rebuild(&files);
        assert!(view.rows.is_empty());
    }
}
