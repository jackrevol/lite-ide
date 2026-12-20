use super::*;
use crate::codex::{self, Action, Session, Transcript};
use jobs::Job;
#[derive(Default)]
pub(super) struct Sessions {
    pub items: Vec<Session>,
    selected: Option<String>,
    child: bool,
    pending: Option<Job<Transcript>>,
    view: Transcript,
    drafts: HashMap<String, String>,
    last: Option<Instant>,
    error: String,
    recent: [Option<String>; 2],
    show_all: bool,
    focus_tab: bool,
    pub(super) active_close: Option<e::Pos2>,
}
impl Sessions {
    pub fn back(&mut self) {
        self.selected = None;
    }
    fn request(&mut self, ctx: &e::Context, path: PathBuf, action: Action) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.pending = Some(Job::run(ctx, move || codex::transcript(path, id, action)));
        self.last = Some(Instant::now());
    }
    fn choose(&mut self, id: String, child: bool, ctx: &e::Context, path: &Path) {
        if self.selected.as_ref() == Some(&id) {
            return;
        }
        self.recent[child as usize] = Some(id.clone());
        self.child = child;
        self.selected = Some(id);
        self.view = Default::default();
        self.error.clear();
        self.request(ctx, path.to_owned(), Action::Read);
    }
    pub fn render(&mut self, ui: &mut Ui, path: &Path) -> bool {
        let Some(id) = self.selected.clone() else {
            return false;
        };
        if let Some(job) = &self.pending
            && let Some(result) = job.poll()
        {
            self.pending = None;
            match result {
                Ok(data) => {
                    self.view = data;
                    self.error.clear();
                }
                Err(e) => self.error = e.to_string(),
            }
        }
        let running = self.items.iter().any(|s| s.id == id && s.status.active())
            || self.view.active.is_some();
        let mut back = false;
        ui.horizontal_wrapped(|ui| {
            if let Some(s) = self.items.iter().find(|s| s.id == id) {
                let (r, _) = ui.allocate_exact_size(vec2(16., 18.), e::Sense::hover());
                chrome::indicator(ui, r.center(), s.status);
                ui.label(muted(s.status.label()));
            }
            back = ui.button("터미널로 돌아가기").clicked();
            if self.pending.is_some() {
                ui.spinner();
            } else if ui.button("대화 새로고침").clicked()
                || running
                    && self
                        .last
                        .is_none_or(|t| t.elapsed() > Duration::from_secs(4))
            {
                self.request(ui.ctx(), path.to_owned(), Action::Read);
            }
            if self.pending.is_none()
                && self.child
                && let Some(turn) = self.view.active.clone()
                && ui.button("작업 중단").clicked()
            {
                self.request(ui.ctx(), path.to_owned(), Action::Interrupt(turn));
            }
        });
        if back {
            self.selected = None;
            return false;
        }
        if running {
            ui.ctx().request_repaint_after(Duration::from_secs(4));
        }
        if !self.error.is_empty() {
            ui.colored_label(RED, &self.error);
        }
        if self.child {
            ui.horizontal(|ui| {
                let draft = self.drafts.entry(id.clone()).or_default();
                editor::line(ui, ("agent-draft", &id), draft, |edit| {
                    edit.hint_text("서브에이전트에게 추가 지시")
                });
                if ui
                    .add_enabled(
                        self.pending.is_none() && !running && !draft.trim().is_empty(),
                        e::Button::new("보내기"),
                    )
                    .clicked()
                {
                    let msg = std::mem::take(draft);
                    self.request(ui.ctx(), path.to_owned(), Action::Send(msg));
                }
            });
        } else {
            ui.label(muted(
                "메인 세션의 입력과 승인은 Codex 터미널에서 진행해 주세요.",
            ));
        }
        e::ScrollArea::vertical()
            .id_salt(&id)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for line in &self.view.lines {
                    ui.separator();
                    ui.add(e::Label::new(line).wrap().selectable(true));
                }
            });
        true
    }
}

#[derive(Clone, PartialEq)]
enum Target {
    Term(Kind),
    Session(String, bool),
    File(String),
}

impl TreeState {
    pub(super) fn tabs(
        &mut self,
        ui: &mut Ui,
        retention: u32,
        dirty: &mut bool,
        btn: &mut Option<e::Pos2>,
        error: &mut Option<String>,
    ) -> bool {
        self.sessions.active_close = None;
        let main_status = self.status(Kind::Codex);
        let now = chrono::Local::now().timestamp();
        let mut visible = self
            .sessions
            .items
            .iter()
            .filter(|s| {
                !s.status.finished()
                    || self.sessions.show_all
                    || (self.task.hidden.get(&s.id).is_none_or(|at| *at < s.updated)
                        && (retention == 0
                            || s.updated == 0
                            || now - s.updated < retention as i64 * 86400))
            })
            .collect::<Vec<_>>();
        visible.sort_by_key(|s| {
            let rank = if !s.child {
                0
            } else {
                match s.status {
                    Status::Running => 1,
                    Status::Waiting => 2,
                    _ => 3,
                }
            };
            (rank, &s.id)
        });
        let mut current = match self.tab {
            Tab::Diff => Target::File(self.diff.as_ref().map(|d| d.0.clone()).unwrap_or_default()),
            Tab::Terminal(kind) => self
                .sessions
                .selected
                .as_ref()
                .filter(|id| kind == Kind::Codex && visible.iter().any(|s| &s.id == *id))
                .map_or(Target::Term(kind), |id| {
                    Target::Session(id.clone(), self.sessions.child)
                }),
        };
        if let Target::Term(Kind::Codex) = current {
            self.sessions.selected = None;
        }
        let mut chosen = None;
        let mut close = None;
        let mut close_all = false;
        let mut create = false;
        let mut files = self.panel.diffs.clone();
        if let Some((path, _)) = &self.diff
            && !files.contains(path)
        {
            files.push(path.clone());
        }
        let mut group = match &current {
            Target::File(_) => 2,
            Target::Session(_, true) => 1,
            _ => 0,
        };
        Frame::new().fill(chrome::surface(ui)).show(ui, |ui| {
            chrome::compact(ui);
            bar(ui, 37., |ui| {
                ui.spacing_mut().item_spacing.x = 1.;
                ui.add_space(5.);
                let main = chrome::label_tab(ui, "메인", group == 0, true);
                *btn = Some(main.rect.center());
                if main.clicked() && group != 0 {
                    let next = self.sessions.recent[0]
                        .as_ref()
                        .filter(|id| visible.iter().any(|s| &s.id == *id))
                        .map(|id| Target::Session(id.clone(), false))
                        .unwrap_or(Target::Term(if self.task.shell {
                            Kind::Shell
                        } else {
                            Kind::Codex
                        }));
                    chosen = Some(next);
                    group = 0;
                }
                let child = visible
                    .iter()
                    .find(|s| Some(&s.id) == self.sessions.recent[1].as_ref())
                    .or_else(|| visible.iter().find(|s| s.child));
                if chrome::label_tab(ui, "서브", group == 1, child.is_some()).clicked()
                    && group != 1
                    && let Some(s) = child
                {
                    chosen = Some(Target::Session(s.id.clone(), true));
                    group = 1;
                }
                if chrome::label_tab(ui, "파일", group == 2, !files.is_empty()).clicked()
                    && group != 2
                {
                    chosen = self
                        .diff
                        .as_ref()
                        .map(|d| Target::File(d.0.clone()))
                        .or_else(|| files.last().cloned().map(Target::File));
                    group = 2;
                }
                if let Some(next) = &chosen {
                    current = next.clone();
                }
                ui.add_space(5.);
                ui.separator();
                let mut entries = Vec::new();
                if group == 0 {
                    let title = if self.task.name.is_empty() {
                        file_name(&self.tree.root)
                    } else {
                        self.task.name.clone()
                    };
                    let kind = if self.task.shell {
                        Kind::Shell
                    } else {
                        Kind::Codex
                    };
                    let status = |k| {
                        Some(if k == Kind::Codex {
                            main_status
                        } else {
                            Status::Disconnected
                        })
                    };
                    entries.push((
                        Target::Term(kind),
                        title,
                        Icon::Terminal,
                        status(kind),
                        false,
                    ));
                    let other = if self.task.shell {
                        Kind::Codex
                    } else {
                        Kind::Shell
                    };
                    if self.terminals.contains_key(&other) {
                        entries.push((
                            Target::Term(other),
                            other.label().to_owned(),
                            Icon::Terminal,
                            status(other),
                            false,
                        ));
                    }
                }
                if group == 2 {
                    for path in &files {
                        entries.push((
                            Target::File(path.clone()),
                            file_name(Path::new(path)),
                            Icon::File,
                            None,
                            true,
                        ));
                    }
                } else {
                    for s in visible.iter().filter(|s| s.child == (group == 1)) {
                        entries.push((
                            Target::Session(s.id.clone(), s.child),
                            format!("{} · {}", if s.child { "서브" } else { "세션" }, s.title),
                            if s.child { Icon::Bot } else { Icon::Code },
                            Some(
                                if !s.child && s.id == self.task.thread && self.bridge.is_some() {
                                    main_status
                                } else {
                                    s.status
                                },
                            ),
                            s.child && s.status.finished(),
                        ));
                    }
                }
                ui.spacing_mut().item_spacing.x = 0.;
                let w = (ui.available_width() - if group == 1 { 83. } else { 56. }).max(34.);
                let limit = (w / entries.len().max(1) as f32).floor().clamp(105., 180.);
                let mut focus_next = false;
                ui.allocate_ui_with_layout(
                    vec2(w, 36.),
                    e::Layout::left_to_right(e::Align::Center),
                    |ui| {
                        e::ScrollArea::horizontal()
                            .scroll_bar_visibility(
                                e::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .id_salt(("tabs", &self.tree.root, group))
                            .show(ui, |ui| {
                                ui.spacing_mut().interact_size.y = 36.;
                                ui.horizontal(|ui| {
                                    for (i, (target, title, glyph, status, closable)) in
                                        entries.iter().enumerate()
                                    {
                                        let active = &current == target;
                                        let (item, x) = chrome::tab(
                                            ui, title, *glyph, active, *status, *closable, limit,
                                        );
                                        let item = item.on_hover_text(match target {
                                            Target::File(path) => {
                                                format!("{} · {}", self.task.name, path)
                                            }
                                            Target::Term(_) => {
                                                format!(
                                                    "{} · 터미널 · {}",
                                                    self.tree.root.display(),
                                                    status.map(Status::label).unwrap_or("")
                                                )
                                            }
                                            _ => format!(
                                                "{} · {}",
                                                title,
                                                status.map(Status::label).unwrap_or("")
                                            ),
                                        });
                                        if active {
                                            self.sessions.active_close =
                                                x.as_ref().map(|r| r.rect.center());
                                            if self.sessions.focus_tab {
                                                item.request_focus();
                                                self.sessions.focus_tab = false;
                                            }
                                        }
                                        if item.clicked()
                                            && !x.as_ref().is_some_and(|r| r.clicked())
                                        {
                                            chosen = Some(target.clone());
                                        }
                                        if item.has_focus() {
                                            ui.memory_mut(|m| {
                                                m.set_focus_lock_filter(
                                                    item.id,
                                                    e::EventFilter {
                                                        horizontal_arrows: true,
                                                        ..Default::default()
                                                    },
                                                )
                                            });
                                            let dest = ui.input(|i| {
                                                if i.key_pressed(e::Key::ArrowLeft) {
                                                    Some((entries.len() - 1) % entries.len())
                                                } else if i.key_pressed(e::Key::ArrowRight) {
                                                    Some(1)
                                                } else {
                                                    None
                                                }
                                            });
                                            let next = if ui.input(|i| i.key_pressed(e::Key::Home))
                                            {
                                                Some(0)
                                            } else if ui.input(|i| i.key_pressed(e::Key::End)) {
                                                Some(entries.len() - 1)
                                            } else {
                                                dest.map(|d| (i + d) % entries.len())
                                            };
                                            if let Some(n) = next {
                                                chosen = Some(entries[n].0.clone());
                                                item.surrender_focus();
                                                focus_next = true;
                                            }
                                        }
                                        if active {
                                            let last =
                                                ui.id().with(("last-tab", &self.tree.root, group));
                                            let signature = e::Id::new((
                                                i,
                                                title,
                                                entries.len(),
                                                w.round() as i32,
                                            ));
                                            if ui.data(|d| d.get_temp::<e::Id>(last))
                                                != Some(signature)
                                            {
                                                item.scroll_to_me_animation(
                                                    None,
                                                    e::style::ScrollAnimation::none(),
                                                );
                                                ui.data_mut(|d| d.insert_temp(last, signature));
                                            }
                                        }
                                        let mut dismiss = false;
                                        if let Target::Session(id, false) = target
                                            && id != &self.task.thread
                                            && status.is_some_and(Status::finished)
                                        {
                                            item.context_menu(|ui| {
                                                if ui
                                                    .button("이 세션 탭 닫기")
                                                    .on_hover_text("Codex 원본 대화는 유지됩니다.")
                                                    .clicked()
                                                {
                                                    dismiss = true;
                                                    ui.close();
                                                }
                                            });
                                        }
                                        if dismiss || x.is_some_and(|r| r.clicked()) {
                                            focus_next = group == 1 || entries.len() > 1;
                                            close = Some(target.clone());
                                            if active {
                                                chosen = entries
                                                    .get(i + 1)
                                                    .or_else(|| {
                                                        i.checked_sub(1)
                                                            .and_then(|n| entries.get(n))
                                                    })
                                                    .map(|v| v.0.clone())
                                                    .or(Some(Target::Term(if self.task.shell {
                                                        Kind::Shell
                                                    } else {
                                                        Kind::Codex
                                                    })));
                                            }
                                        }
                                    }
                                });
                            });
                    },
                );
                if focus_next {
                    self.sessions.focus_tab = true;
                    ui.ctx().request_repaint();
                }
                if group == 1 {
                    ui.add_enabled_ui(entries.iter().any(|item| item.4), |ui| {
                        close_all = icon(ui, Icon::CloseFinished, "종료된 서브에이전트 일괄 닫기")
                            .clicked();
                    });
                }
                if icon(ui, Icon::Add, "새 작업  ·  Ctrl/⌘ N").clicked() {
                    create = true;
                }
                e::Popup::menu(&icon(ui, Icon::More, "탭 메뉴")).show(|ui| {
                    for kind in [Kind::Codex, Kind::Shell] {
                        if ui.button(format!("{} 터미널", kind.label())).clicked() {
                            chosen = Some(Target::Term(kind));
                            ui.close();
                        }
                    }
                    ui.checkbox(&mut self.sessions.show_all, "닫은 세션과 종료 기록 포함");
                });
            });
        });
        if close_all {
            for s in visible.iter().filter(|s| s.child && s.status.finished()) {
                self.task.hidden.insert(s.id.clone(), s.updated);
            }
            self.sessions.show_all = false;
            if group == 1 {
                chosen = visible
                    .iter()
                    .find(|s| s.child && !s.status.finished())
                    .map(|s| Target::Session(s.id.clone(), s.child))
                    .or(Some(Target::Term(if self.task.shell {
                        Kind::Shell
                    } else {
                        Kind::Codex
                    })));
            }
            *dirty = true;
        }
        match close {
            Some(Target::File(path)) => {
                self.close_file(&path, error);
                chosen = None;
            }
            Some(Target::Session(id, _)) => {
                if let Some(s) = visible.iter().find(|s| s.id == id) {
                    self.task.hidden.insert(id, s.updated);
                    self.sessions.show_all = false;
                    *dirty = true;
                }
            }
            _ => {}
        }
        match chosen {
            Some(Target::Term(kind)) => {
                self.sessions.back();
                self.sessions.recent[0] = None;
                self.task.shell = kind == Kind::Shell;
                self.tab = Tab::Terminal(kind);
                *dirty = true;
            }
            Some(Target::Session(id, child)) => {
                self.tab = Tab::Terminal(Kind::Codex);
                self.sessions.choose(id, child, ui.ctx(), &self.tree.root);
            }
            Some(Target::File(path)) => {
                if self.diff.as_ref().is_some_and(|d| d.0 == path) {
                    self.tab = Tab::Diff;
                } else if let Some(i) = self.files.iter().position(|f| f.path == path) {
                    *error = self.open_file(i).err().map(|e| e.to_string());
                }
            }
            None => {}
        }
        create
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subagent_drafts_keep_the_last_syllable_when_switching_while_typing() {
        use e::{Event, ImeEvent};
        let mut ws = Workspace::new(None);
        let ctx = e::Context::default();
        let mut sessions = Sessions {
            child: true,
            selected: Some("a".into()),
            ..Default::default()
        };
        let mut frame = |sessions: &mut Sessions, events| {
            let mut raw = e::RawInput {
                events,
                ..Default::default()
            };
            let deferred = ws.route_input(&ctx, &mut raw);
            let _ = ctx.run(raw, |ctx| {
                e::CentralPanel::default().show(ctx, |ui| {
                    sessions.render(ui, Path::new("."));
                });
            });
            deferred
        };
        let click = || {
            let pos = e::pos2(25., 38.);
            let mut events = vec![Event::PointerMoved(pos)];
            for pressed in [true, false] {
                events.push(Event::PointerButton {
                    pos,
                    pressed,
                    button: e::PointerButton::Primary,
                    modifiers: e::Modifiers::NONE,
                });
            }
            events
        };
        let commit = |s: &str| Event::Ime(ImeEvent::Commit(s.into()));
        let mark = |s: &str| Event::Ime(ImeEvent::Preedit(s.into()));
        frame(&mut sessions, vec![]);
        frame(&mut sessions, click());
        assert!(ctx.wants_keyboard_input());
        let mut events = vec![commit("첫 "), mark("글")];
        events.extend(click());
        events.extend([commit("글"), commit("두 "), mark("번")]);
        let switch = frame(&mut sessions, events);
        assert_eq!(sessions.drafts["a"], "첫 글");
        let original = ctx.memory(|m| m.focused()).unwrap();
        sessions.back();
        sessions.selected = Some("b".into());
        let typing = frame(&mut sessions, switch);
        // 두 번째 입력란이 처음 그려지고 나서 포커스를 받습니다.
        frame(&mut sessions, click());
        frame(&mut sessions, typing);
        assert_eq!(sessions.drafts["b"], "두 번");
        sessions.back();
        sessions.selected = Some("a".into());
        ctx.memory_mut(|m| m.request_focus(original));
        frame(&mut sessions, vec![mark("자")]);
        assert_eq!(sessions.drafts["a"], "첫 글자");
        assert!(sessions.pending.is_none());
    }

    #[test]
    fn subagent_close_stays_in_tab_and_keeps_main_terminal() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let status = crate::jobs::command("git")
            .args(["init", "-q"])
            .current_dir(dir.path())
            .status()?;
        assert!(status.success());
        let mut ws = Workspace::new(Some(dir.path()));
        let state = &mut ws.trees[0];
        let ctx = e::Context::default();
        let id = "00000000-aaaa-bbbb-cccc-123456789abc".to_string();
        state.sessions.items.push(Session {
            id: id.clone(),
            title: "아주 긴 이름의 서브에이전트 탭 동작 검증".into(),
            child: true,
            status: Status::Running,
            updated: 0,
        });
        state.sessions.selected = Some(id.clone());
        state.sessions.child = true;
        let draw = |state: &mut TreeState, events| {
            let input = e::RawInput {
                events,
                screen_rect: Some(e::Rect::from_min_size(e::Pos2::ZERO, vec2(470., 300.))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                e::CentralPanel::default()
                    .frame(Frame::NONE)
                    .show(ctx, |ui| {
                        state.tabs(ui, 0, &mut false, &mut None, &mut None);
                    });
            });
        };
        draw(state, vec![]);
        assert!(state.sessions.active_close.is_none());
        state.sessions.items[0].status = Status::Completed;
        draw(state, vec![]);
        let pos = state
            .sessions
            .active_close
            .expect("종료된 서브 탭에 닫기 버튼이 없습니다.");
        assert!(pos.x < 470. - 65. && (9.0..=27.0).contains(&pos.y));
        let mut events = vec![e::Event::PointerMoved(pos)];
        for pressed in [true, false] {
            events.push(e::Event::PointerButton {
                pos,
                button: e::PointerButton::Primary,
                pressed,
                modifiers: e::Modifiers::NONE,
            });
        }
        draw(state, events);
        assert!(state.task.hidden.contains_key(&id));
        assert!(state.sessions.selected.is_none());
        assert!(state.tab == Tab::Terminal(Kind::Codex));
        Ok(())
    }
}
