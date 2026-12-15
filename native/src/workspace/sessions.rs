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
    text: String,
    last: Option<Instant>,
    error: String,
    children: bool,
    show_all: bool,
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
    pub fn render(
        &mut self,
        ui: &mut Ui,
        path: &Path,
        task: &mut Task,
        retention: u32,
        dirty: &mut bool,
    ) -> bool {
        let mut chosen = None;
        let now = chrono::Local::now().timestamp();
        let visible = |s: &Session| {
            s.running
                || self.show_all
                || (task.hidden.get(&s.id).is_none_or(|at| *at < s.updated)
                    && (retention == 0
                        || s.updated == 0
                        || now - s.updated < retention as i64 * 86400))
        };
        let children = self.items.iter().filter(|s| s.child && visible(s)).count();
        let parents = self.items.iter().filter(|s| !s.child && visible(s)).count();
        if self.items.is_empty() {
            return false;
        }
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.children, false, format!("메인 {parents}"));
            ui.selectable_value(&mut self.children, true, format!("서브 {children}"));
            ui.checkbox(&mut self.show_all, "종료 기록 포함");
            if ui.small_button("완료 탭 닫기").clicked() {
                for session in self
                    .items
                    .iter()
                    .filter(|s| !s.running && s.child == self.children)
                {
                    task.hidden.insert(session.id.clone(), session.updated);
                }
                *dirty = true;
                self.selected = None;
                self.show_all = false;
            }
        });
        e::ScrollArea::horizontal()
            .id_salt("session-tabs")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for s in self.items.iter().filter(|s| s.child == self.children) {
                        if !self.show_all
                            && !s.running
                            && (task.hidden.get(&s.id).is_some_and(|at| *at >= s.updated)
                                || retention > 0
                                    && s.updated > 0
                                    && now - s.updated >= retention as i64 * 86400)
                        {
                            continue;
                        }
                        let label = format!(
                            "{} {}",
                            if s.running { "●" } else { "○" },
                            s.title.chars().take(18).collect::<String>()
                        );
                        if ui
                            .add_sized(
                                [154., 26.],
                                e::Button::selectable(self.selected.as_ref() == Some(&s.id), label)
                                    .truncate(),
                            )
                            .on_hover_text(&s.title)
                            .clicked()
                        {
                            chosen = Some(s.id.clone());
                            self.child = s.child;
                        }
                        if !s.running && ui.small_button("×").clicked() {
                            task.hidden.insert(s.id.clone(), s.updated);
                            *dirty = true;
                            if self.selected.as_ref() == Some(&s.id) {
                                self.selected = None;
                            }
                        }
                    }
                });
            });
        if let Some(id) = chosen {
            self.selected = Some(id);
            self.view = Default::default();
            self.text.clear();
            self.error.clear();
            self.request(ui.ctx(), path.to_owned(), Action::Read);
        }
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
        let running =
            self.items.iter().any(|s| s.id == id && s.running) || self.view.active.is_some();
        let mut back = false;
        ui.horizontal_wrapped(|ui| {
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
                ui.add(
                    e::TextEdit::singleline(&mut self.text).hint_text("서브에이전트에게 추가 지시"),
                );
                if ui
                    .add_enabled(
                        self.pending.is_none() && !running && !self.text.trim().is_empty(),
                        e::Button::new("보내기"),
                    )
                    .clicked()
                {
                    let msg = std::mem::take(&mut self.text);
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
