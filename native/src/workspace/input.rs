use super::*;
use e::{Event, Key};

// egui는 UI를 그리기 전에 Tab·방향키로 포커스를 옮깁니다.
// 이전 프레임에서 입력을 받던 PTY에만 전달하고, 창과 메뉴는 직접 입력을 처리합니다.
impl Workspace {
    pub fn route_input(&mut self, ctx: &e::Context, raw: &mut e::RawInput) {
        if self.dialog.is_some() {
            tasks::route_editor_input(ctx, &mut raw.events);
            return;
        }
        if self.tools.open() || e::Popup::is_any_open(ctx) {
            return;
        }
        // 검색 표시줄이 열려 있어도 실제 입력란에 포커스가 있을 때만 키를 넘깁니다.
        let target = self.keyboard.filter(|(index, kind)| {
            *index == self.index
                && self
                    .trees
                    .get(*index)
                    .is_some_and(|tree| tree.tab == Tab::Terminal(*kind))
                && !ctx.wants_keyboard_input()
        });
        let mut routing = true;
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
            if matches!(event, Event::WindowFocused(false)) {
                self.blur_terminal(target);
                composing = false;
                return true;
            }
            if let Event::Ime(ime) = event {
                composing = matches!(ime,e::ImeEvent::Preedit(s) if !s.is_empty());
            }
            if let Event::Key {
                key,
                pressed: true,
                modifiers: m,
                ..
            } = event
                && !composing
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
    }
    pub(super) fn blur_terminal(&mut self, target: Option<(usize, Kind)>) {
        if let Some((index, kind)) = target
            && let Some(term) = self
                .trees
                .get_mut(index)
                .and_then(|tree| tree.terminals.get_mut(&kind))
        {
            term.blur();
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
