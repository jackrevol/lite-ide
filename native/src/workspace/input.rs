use super::*;
use e::{Event, Key};

// 입력란이 화면에서 사라지기 전에 같은 프레임에 들어온 마지막 조합을 먼저 반영합니다.
// 클릭 다음의 입력은 새 포커스가 정해진 직후 처리합니다.
fn defer_input(events: &mut Vec<Event>, editing: bool) -> Vec<Event> {
    let mut updated = false;
    for (i, event) in events.iter().enumerate() {
        let key = editing && editor::focus_key(event);
        let lost = matches!(event, Event::WindowFocused(false));
        if editing
            && updated
            && (key || lost || matches!(event, Event::PointerButton { pressed: true, .. }))
        {
            return events.split_off(i);
        }
        if key
            || lost
            || matches!(
                event,
                Event::PointerButton {
                    button: e::PointerButton::Primary,
                    pressed: false,
                    ..
                }
            )
        {
            if events[i + 1..].iter().any(|event| {
                matches!(
                    event,
                    Event::Key { pressed: true, .. }
                        | Event::Text(_)
                        | Event::Ime(_)
                        | Event::Paste(_)
                )
            }) {
                return events.split_off(i + 1);
            }
            break;
        }
        updated |= matches!(
            event,
            Event::Ime(e::ImeEvent::Preedit(_) | e::ImeEvent::Commit(_))
                | Event::Text(_)
                | Event::Paste(_)
        );
    }
    vec![]
}

// egui는 UI를 그리기 전에 Tab·방향키로 포커스를 옮깁니다.
// 이전 프레임에서 입력을 받던 PTY에만 전달하고, 창과 메뉴는 직접 입력을 처리합니다.
impl Workspace {
    pub fn route_input(&mut self, ctx: &e::Context, raw: &mut e::RawInput) -> Vec<Event> {
        let after_click = defer_input(&mut raw.events, ctx.wants_keyboard_input());
        raw.events.retain(|event| self.ime.accept(event));
        if let Some(mark) = editor::route_editor_input(ctx, &mut raw.events) {
            self.ime.finish(mark);
        }
        if self.dialog.is_some() || self.tools.open() {
            return after_click;
        }
        // 검색 표시줄이 열려 있어도 실제 입력란에 포커스가 있을 때만 키를 넘깁니다.
        let visible = self.keyboard.filter(|(index, kind)| {
            *index == self.index
                && self
                    .trees
                    .get(*index)
                    .is_some_and(|tree| tree.tab == Tab::Terminal(*kind))
        });
        let mut target = visible.filter(|_| !ctx.wants_keyboard_input());
        let mut routing = true;
        let mut popup = e::Popup::is_any_open(ctx);
        let mut composing = target.is_some_and(|(index, kind)| {
            self.trees[index]
                .terminals
                .get(&kind)
                .is_some_and(Terminal::composing)
        });
        raw.events.retain(|event| {
            if !routing {
                return true;
            }
            // 다른 앱에서 돌아와 터미널을 누른 직후의 키까지 한 프레임에 들어옵니다.
            // 메뉴가 실제로 덮고 있는 위치라면 클릭과 키를 계속 메뉴로 보냅니다.
            if let Event::PointerButton {
                pos,
                button: e::PointerButton::Primary,
                pressed: true,
                ..
            } = event
                && visible.is_some()
                && (popup || target.is_none())
                && self.terminal_area.contains(*pos)
                && ctx
                    .layer_id_at(*pos)
                    .is_none_or(|layer| layer.order == e::Order::Background)
            {
                if popup {
                    e::Popup::close_all(ctx);
                    popup = false;
                }
                ctx.memory_mut(|m| m.stop_text_input());
                target = visible;
                composing = false;
                return true;
            }
            if popup {
                if matches!(event, Event::WindowFocused(false)) {
                    e::Popup::close_all(ctx);
                }
                return true;
            }
            if matches!(event, Event::WindowFocused(false)) {
                self.blur_terminal(target);
                composing = false;
                return true;
            }
            match event {
                Event::Ime(e::ImeEvent::Preedit(s)) => composing = !s.is_empty(),
                Event::Ime(e::ImeEvent::Commit(_) | e::ImeEvent::Disabled)
                | Event::Text(_)
                | Event::Paste(_) => composing = false,
                _ => {}
            }
            if let Event::Key {
                key,
                pressed: true,
                modifiers: m,
                ..
            } = event
                && (!composing
                    || ((m.ctrl || m.mac_cmd || m.command)
                        && !m.alt
                        && matches!(key, Key::F | Key::K | Key::N | Key::Comma)))
            {
                if *key == Key::Escape
                    && target.is_some_and(|(index, _)| self.trees[index].panel.search.is_some())
                {
                    return true;
                }
                if !(m.ctrl || m.mac_cmd || m.command) || m.alt {
                    return self.send_terminal_key(ctx, target, event, raw.modifiers);
                }
                match key {
                    Key::Comma => self.open_page(tools::Page::Settings, ctx),
                    Key::K => self.open_page(tools::Page::Jump, ctx),
                    Key::N => {
                        if self.trees.is_empty() {
                            self.open_page(tools::Page::Project, ctx)
                        } else {
                            self.begin_creation()
                        }
                    }
                    Key::B if m.shift => {
                        self.saved.preferences.hide_changes ^= true;
                        self.dirty = true;
                        return false;
                    }
                    Key::F if target.is_some() => {
                        let (index, _) = target.unwrap();
                        self.trees[index]
                            .panel
                            .search
                            .get_or_insert_default()
                            .focused = false;
                    }
                    _ => return self.send_terminal_key(ctx, target, event, raw.modifiers),
                }
                routing = false;
                return false;
            }
            self.send_terminal_key(ctx, target, event, raw.modifiers)
        });
        after_click
    }
    pub(super) fn blur_terminal(&mut self, target: Option<(usize, Kind)>) {
        if let Some((index, kind)) = target
            && let Some(term) = self
                .trees
                .get_mut(index)
                .and_then(|tree| tree.terminals.get_mut(&kind))
        {
            match term.blur() {
                Ok(Some(text)) => self.ime.finish(text),
                Ok(None) => {}
                Err(err) => self.error = Some(err.to_string()),
            }
        }
    }

    fn send_terminal_key(
        &mut self,
        ctx: &e::Context,
        target: Option<(usize, Kind)>,
        event: &Event,
        modifiers: e::Modifiers,
    ) -> bool {
        let Some((i, kind)) = target else { return true };
        if !matches!(
            event,
            Event::Key { .. }
                | Event::Ime(_)
                | Event::Text(_)
                | Event::Paste(_)
                | Event::Copy
                | Event::Cut
        ) {
            return true;
        }
        if kind == Kind::Codex
            && matches!(event,Event::Key{key:Key::V,pressed:true,modifiers:m,..} if m.ctrl||m.command||m.mac_cmd)
            && let Some(dir) = &self.directory
            && self.trees[i].bridge.is_some()
            && let Ok(path) = attachments::manifest(dir, &self.trees[i].task.attachment_id)
            && let Ok(code) = attachments::clipboard(&path)
        {
            if let Some(term) = self.trees[i].terminals.get_mut(&kind)
                && let Err(err) = term.input(&Event::Paste(code))
            {
                self.error = Some(err.to_string());
            }
            return false;
        }
        if let Some(term) = self.trees[i].terminals.get_mut(&kind)
            && let Err(err) = term.route(ctx, event, modifiers, kind)
        {
            self.error = Some(err.to_string());
        }
        false
    }
}

#[cfg(test)]
#[test]
fn menu_and_dialog_input_cannot_leak_to_the_terminal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    assert!(
        crate::jobs::command("git")
            .args(["init", "-q"])
            .current_dir(dir.path())
            .status()?
            .success()
    );
    let mut ws = Workspace::new(Some(dir.path()));
    ws.keyboard = Some((0, Kind::Codex));
    ws.terminal_area = e::Rect::from_min_size(e::Pos2::ZERO, vec2(500., 400.));
    let ctx = e::Context::default();
    let menu = e::Id::new("menu-over-terminal");
    for _ in 0..2 {
        let _ = ctx.run(Default::default(), |ctx| {
            e::Area::new(menu)
                .order(e::Order::Foreground)
                .fixed_pos(e::pos2(10., 10.))
                .show(ctx, |ui| {
                    ui.allocate_space(vec2(100., 100.));
                });
        });
    }
    let click = |pos| Event::PointerButton {
        pos,
        button: e::PointerButton::Primary,
        pressed: true,
        modifiers: e::Modifiers::NONE,
    };
    let inside = e::pos2(40., 40.);
    let outside = e::pos2(350., 250.);
    assert_eq!(ctx.layer_id_at(inside).unwrap().order, e::Order::Foreground);
    e::Popup::open_id(&ctx, menu);
    let mut raw = e::RawInput {
        events: vec![click(inside), Event::Text("메뉴".into())],
        ..Default::default()
    };
    ws.route_input(&ctx, &mut raw);
    assert!(e::Popup::is_any_open(&ctx));
    assert_eq!(raw.events.len(), 2);
    raw.events = vec![Event::WindowFocused(false)];
    ws.route_input(&ctx, &mut raw);
    assert!(!e::Popup::is_any_open(&ctx));
    ws.open_page(tools::Page::Settings, &ctx);
    raw.events = vec![click(outside), Event::Text("설정".into())];
    ws.route_input(&ctx, &mut raw);
    assert_eq!(raw.events.len(), 2);
    Ok(())
}
