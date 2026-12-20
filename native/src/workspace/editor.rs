use egui::{
    Context, Event, Id, ImeEvent, Key, TextBuffer, TextEdit, Ui,
    text::{CCursor, CCursorRange},
    text_edit::{TextEditOutput, TextEditState},
};

// 조합 중인 글자는 일반 선택 영역과 구분합니다. 확정 전에는 편집 기록도 분리해
// 실행 취소로 "한"이 "하", "ㅎ" 순서로 되돌아가지 않게 합니다.
#[derive(Clone, Default)]
struct Composition {
    original: TextEditState,
    replaced: String,
    start: usize,
    end: usize,
    preview: String,
    focus_commit: Option<String>,
}

pub(super) fn id(field: &str) -> Id {
    Id::new(("task-entry", field))
}

pub(super) fn clear(ctx: &Context) {
    ctx.data_mut(|data| {
        for field in ["name", "purpose", "prompt"] {
            data.remove::<Composition>(id(field));
            data.remove::<TextEditState>(id(field));
        }
    });
}

pub(super) fn focus_key(event: &Event) -> bool {
    matches!(event, Event::Key { key, pressed: true, modifiers: m, .. }
        if *key == Key::Tab || ((m.ctrl || m.command || m.mac_cmd) && !m.alt
            && matches!(key, Key::K | Key::N | Key::Comma)))
}

// egui가 Esc나 마우스 클릭으로 포커스를 옮기기 전에 기존 입력란의 조합을 마칩니다.
pub(super) fn route_editor_input(ctx: &Context, events: &mut Vec<Event>) -> Option<String> {
    let id = ctx.memory(|m| m.focused())?;
    let leaving = events.iter().any(|event| {
        matches!(
            event,
            Event::PointerButton { pressed: true, .. } | Event::WindowFocused(false)
        ) || focus_key(event)
    });
    let escape = events.iter().position(|e| {
        matches!(
            e,
            Event::Key {
                key: Key::Escape,
                pressed: true,
                ..
            }
        )
    });
    if !leaving && escape.is_none() {
        return None;
    }
    let mut mark = ctx.data(|d| d.get_temp::<Composition>(id))?;
    if let Some(index) = escape {
        events[index] = Event::Ime(ImeEvent::Preedit(String::new()));
    } else if leaving {
        // 마지막 확정과 다음 음절의 조합이 클릭과 함께 들어올 때, 두 글자 모두
        // 원래 편집 위치에 남기되 조합 중간 단계는 한 번만 반영합니다.
        let mut preview = None;
        events.retain(|event| {
            match event {
                Event::Ime(ImeEvent::Commit(s)) if !s.is_empty() => {
                    mark.focus_commit.get_or_insert_default().push_str(s);
                    preview = None;
                }
                Event::Ime(ImeEvent::Preedit(s)) => preview = Some(s.clone()),
                _ => {}
            }
            !matches!(event, Event::Ime(_))
        });
        if mark.focus_commit.is_none() && preview.is_none() {
            // 세션을 바꾸면 이전 입력란이 다시 그려지지 않을 수 있습니다.
            // 복귀 후 첫 조합이 이미 남긴 글자를 교체하지 않도록 지금 끝냅니다.
            ctx.data_mut(|d| d.remove::<Composition>(id));
            mark.original
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(mark.end))));
            mark.original.store(ctx, id);
            return Some(mark.preview);
        }
        if let Some(last) = &preview {
            mark.focus_commit.get_or_insert_default().push_str(last);
        }
        ctx.data_mut(|d| d.insert_temp(id, mark));
        return preview;
    }
    None
}

fn prepare(ctx: &Context, id: Id, text: &mut String) -> Option<(TextEditState, String, usize)> {
    let focused = ctx.memory(|m| m.has_focus(id));
    // Enabled/Disabled는 입력기 상태 알림입니다. 확정이나 새 조합 문자열 없이
    // 상태만 바뀐 경우 기존 글자를 지우지 않고, 늦게 온 확정도 같은 구간에 적용합니다.
    let updating = focused
        && ctx.input(|i| {
            i.events.iter().any(|event| {
                matches!(event, Event::Ime(ImeEvent::Preedit(_)))
                    || matches!(event, Event::Ime(ImeEvent::Commit(s)) if !s.is_empty())
            })
        });
    if !updating
        && focused
        && !ctx.input(|i| {
            i.pointer.any_pressed()
                || i.events.iter().any(|e| {
                    matches!(
                        e,
                        Event::WindowFocused(false)
                            | Event::Text(_)
                            | Event::Paste(_)
                            | Event::Cut
                            | Event::Key { pressed: true, .. }
                    )
                })
        })
    {
        return None;
    }

    let mark = ctx
        .data_mut(|d| d.remove_temp::<Composition>(id))
        .filter(|mark| {
            text.chars()
                .skip(mark.start)
                .take(mark.end - mark.start)
                .eq(mark.preview.chars())
        });
    let composing = mark.is_some();
    if let Some(mark) = mark {
        let mut original = mark.original;
        if let Some(commit) = mark.focus_commit {
            text.delete_char_range(mark.start..mark.end);
            let end = mark.start + text.insert_text(&commit, mark.start);
            original
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(end))));
        } else if updating {
            text.delete_char_range(mark.start..mark.end);
            text.insert_text(&mark.replaced, mark.start);
        } else {
            // 클릭이나 일반 편집으로 조합을 끝내면 보이던 글자 뒤에서 계속합니다.
            original
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(mark.end))));
        }
        original.store(ctx, id);
    }
    if !updating {
        return None;
    }

    // egui 기본 IME 처리는 조합과 같은 프레임의 방향키·Backspace를 버립니다.
    // 확정 글자는 원래 이벤트 순서로 편집하고 마지막 미확정 글자만 표시합니다.
    let (preview, edited) = ctx.input_mut(|i| {
        let mut preview = String::new();
        let mut edited = false;
        let committing = i
            .events
            .iter()
            .any(|e| matches!(e, Event::Ime(ImeEvent::Commit(s)) if !s.is_empty()));
        i.events.retain_mut(|event| {
            match event {
                Event::Ime(ImeEvent::Enabled) => return false,
                Event::Ime(ImeEvent::Disabled) => return false,
                Event::Ime(ImeEvent::Preedit(s)) => {
                    preview = std::mem::take(s);
                    return false;
                }
                Event::Ime(ImeEvent::Commit(s)) => {
                    preview.clear();
                    if s.is_empty() {
                        return false;
                    }
                    *event = Event::Text(std::mem::take(s));
                    edited = true;
                }
                // IME가 글자를 한 단계 지운 경우에는 앞의 확정 글자까지 지우지 않습니다.
                Event::Key {
                    key: Key::Backspace,
                    ..
                } if !committing && (composing || !preview.is_empty()) => return false,
                Event::Text(_) | Event::Paste(_) | Event::Cut => edited = true,
                _ => {}
            }
            true
        });
        let len = preview.chars().count();
        if len > 0 {
            i.events.push(Event::Text(preview));
        }
        (len, edited)
    });
    if preview == 0 {
        return None;
    }
    let original = TextEdit::load_state(ctx, id).unwrap_or_default();
    let mut temporary = TextEditState::default();
    temporary.cursor = original.cursor;
    temporary.store(ctx, id);
    let replaced = original
        .cursor
        .char_range()
        .filter(|r| !edited && !r.is_empty())
        .map(|r| r.slice_str(text).to_owned())
        .unwrap_or_default();
    Some((original, replaced, preview))
}

pub(super) fn show(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    rows: usize,
    hint: &str,
) -> TextEditOutput {
    let preview = prepare(ui.ctx(), id, text);
    let edit = if rows == 1 {
        TextEdit::singleline(text)
    } else {
        TextEdit::multiline(text).desired_rows(rows)
    };
    let font = egui::FontId::proportional(14.);
    let height = ui.fonts_mut(|f| f.row_height(&font)) * rows as f32 + 18.;
    let edit = edit
        .id(id)
        .font(font)
        .desired_width(f32::INFINITY)
        .margin(egui::Margin::same(9))
        .hint_text(hint);
    // 긴 요청을 입력해도 가운데 정렬된 창과 커서가 줄마다 위로 밀리지 않게 합니다.
    let output = if rows == 1 {
        edit.show(ui)
    } else {
        egui::ScrollArea::vertical()
            .id_salt(id)
            .max_height(height)
            .min_scrolled_height(height)
            .show(ui, |ui| edit.show(ui))
            .inner
    };
    finish(ui.ctx(), id, text, preview, &output);
    output
}

// 설정, 검색, 추가 지시도 작업 입력란과 동일하게 조합을 처리합니다.
pub(super) fn line(
    ui: &mut Ui,
    field: impl std::hash::Hash,
    text: &mut String,
    style: impl FnOnce(TextEdit<'_>) -> TextEdit<'_>,
) -> egui::Response {
    let id = ui.make_persistent_id(field);
    let preview = prepare(ui.ctx(), id, text);
    let output = style(TextEdit::singleline(text).id(id)).show(ui);
    finish(ui.ctx(), id, text, preview, &output);
    output.response
}

fn finish(
    ctx: &Context,
    id: Id,
    text: &str,
    preview: Option<(TextEditState, String, usize)>,
    output: &TextEditOutput,
) {
    if let Some((mut original, replaced, len)) = preview
        && let Some(cursor) = output.cursor_range
    {
        let end = cursor.primary.index;
        let start = end.saturating_sub(len);
        if replaced.is_empty() {
            original
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(start))));
        }
        ctx.data_mut(|d| {
            d.insert_temp(
                id,
                Composition {
                    original,
                    replaced,
                    start,
                    end,
                    preview: text.chars().skip(start).take(len).collect(),
                    focus_commit: None,
                },
            )
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, RawInput};

    fn key(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }
    fn preedit(s: &str) -> Event {
        Event::Ime(ImeEvent::Preedit(s.into()))
    }
    fn commit(s: &str) -> Event {
        Event::Ime(ImeEvent::Commit(s.into()))
    }

    struct Field {
        ctx: Context,
        id: Id,
        text: String,
        rows: usize,
    }
    impl Field {
        fn new(rows: usize) -> Self {
            let mut field = Self {
                ctx: Context::default(),
                id: Id::new("field"),
                text: "앞뒤".into(),
                rows,
            };
            field.ctx.memory_mut(|m| m.request_focus(field.id));
            field.frame(vec![]);
            field.frame(vec![key(Key::ArrowLeft)]);
            field
        }
        fn frame(&mut self, mut events: Vec<Event>) -> usize {
            route_editor_input(&self.ctx, &mut events);
            let input = RawInput {
                events,
                ..Default::default()
            };
            let mut caret = None;
            let _ = self.ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let out = show(ui, self.id, &mut self.text, self.rows, "");
                    let range = out.cursor_range.unwrap();
                    assert!(range.is_empty(), "조합 중 선택 영역이 생겼습니다.");
                    caret = Some(range.primary.index);
                });
            });
            caret.unwrap()
        }
    }

    #[test]
    fn leaving_a_field_keeps_its_last_syllable_in_that_field() {
        for source in 0..3 {
            for batched in [false, true] {
                let ctx = Context::default();
                let ids = ["name", "purpose", "prompt"].map(id);
                let mut fields = [String::new(), String::new(), String::new()];
                let mut centers = [egui::Pos2::ZERO; 3];
                let mut frame = |fields: &mut [String; 3], mut events: Vec<Event>| {
                    route_editor_input(&ctx, &mut events);
                    let _ = ctx.run(
                        RawInput {
                            events,
                            ..Default::default()
                        },
                        |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| {
                                for (i, rows) in [1, 2, 5].into_iter().enumerate() {
                                    centers[i] = show(ui, ids[i], &mut fields[i], rows, "")
                                        .response
                                        .rect
                                        .center();
                                }
                            });
                        },
                    );
                    centers
                };
                ctx.memory_mut(|m| m.request_focus(ids[source]));
                frame(&mut fields, vec![]);
                let next = (source + 1) % 3;
                let pos = frame(&mut fields, vec![commit("테"), preedit("스")])[next];
                let mut events = vec![commit("스"), preedit("트")];
                if !batched {
                    frame(&mut fields, std::mem::take(&mut events));
                    frame(&mut fields, vec![Event::Ime(ImeEvent::Disabled)]);
                }
                events.push(Event::PointerMoved(pos));
                for pressed in [true, false] {
                    events.push(Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    });
                }
                frame(&mut fields, events);
                frame(&mut fields, vec![commit("본"), preedit("문")]);
                assert_eq!(
                    fields[source], "테스트",
                    "source={source}, batched={batched}"
                );
                assert_eq!(fields[next], "본문");
            }
        }
    }

    #[test]
    fn middle_composition_keeps_suffix_and_processes_same_frame_keys() {
        for rows in [1, 2, 5] {
            for combined in [true, false] {
                let mut f = Field::new(rows);
                assert_eq!(
                    f.frame(vec![Event::Ime(ImeEvent::Enabled), preedit("ㅎ")]),
                    2
                );
                assert_eq!(f.frame(vec![]), 2);
                assert_eq!(f.frame(vec![preedit("하"), preedit("한")]), 2);
                assert_eq!(f.text, "앞한뒤");
                assert_eq!(
                    f.frame(vec![
                        commit("한"),
                        Event::Ime(ImeEvent::Disabled),
                        Event::Ime(ImeEvent::Enabled),
                        preedit("글")
                    ]),
                    3
                );
                assert_eq!(f.text, "앞한글뒤");
                let mut events = if combined {
                    vec![Event::Ime(ImeEvent::Disabled), commit("글?")]
                } else {
                    vec![
                        commit("글"),
                        Event::Ime(ImeEvent::Disabled),
                        Event::Text("?".into()),
                    ]
                };
                events.push(key(Key::ArrowLeft));
                assert_eq!(f.frame(events), 3);
                assert_eq!(f.text, "앞한글?뒤");
                f.frame(vec![preedit("자")]);
                assert_eq!(f.frame(vec![commit("자"), key(Key::Backspace)]), 3);
                assert_eq!(f.text, "앞한글?뒤");
            }
        }
    }

    #[test]
    fn focus_commits_at_the_old_caret_and_undo_skips_previews() {
        let mut f = Field::new(2);
        f.frame(vec![preedit("ㅎ")]);
        f.frame(vec![preedit("하")]);
        f.frame(vec![preedit("ㅎ"), key(Key::Backspace)]);
        assert_eq!(f.text, "앞ㅎ뒤");
        f.frame(vec![
            commit("한"),
            Event::PointerButton {
                pos: egui::pos2(18., 19.),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ]);
        assert_eq!(f.text, "앞한뒤");
        let mut undo = key(Key::Z);
        if let Event::Key { modifiers, .. } = &mut undo {
            modifiers.command = true;
        }
        f.frame(vec![undo]);
        assert_eq!(f.text, "앞뒤");
    }

    #[test]
    fn delayed_commit_replaces_the_preview_once() {
        let mut f = Field::new(1);
        f.frame(vec![preedit("글")]);
        f.frame(vec![Event::Ime(ImeEvent::Disabled)]);
        assert_eq!(f.text, "앞글뒤");
        f.frame(vec![commit("글"), Event::Ime(ImeEvent::Disabled)]);
        assert_eq!(f.text, "앞글뒤");
        f.frame(vec![preedit("ㅎ")]);
        f.frame(vec![preedit("")]);
        assert_eq!(f.text, "앞글뒤");
    }

    #[test]
    fn deleting_last_consonant_keeps_the_preceding_character() {
        for events in [
            vec![key(Key::Backspace), preedit("")],
            vec![preedit(""), key(Key::Backspace)],
        ] {
            let mut f = Field::new(5);
            f.frame(vec![preedit("ㅎ")]);
            assert_eq!(f.frame(events), 1);
            assert_eq!(f.text, "앞뒤");
        }
    }

    #[test]
    fn long_request_scrolls_inside_the_field_without_moving_the_form() {
        let ctx = Context::default();
        let id = id("prompt");
        ctx.memory_mut(|m| m.request_focus(id));
        let mut text = String::new();
        let mut bottom = None;
        for frame in 0..35 {
            let events = if frame == 1 {
                vec![Event::Paste("요구사항\n".repeat(20))]
            } else if frame == 32 {
                vec![preedit("ㅎ")]
            } else if frame == 33 {
                vec![commit("한?")]
            } else {
                vec![]
            };
            let output = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        show(ui, id, &mut text, 5, "");
                        let y = ui.cursor().top();
                        assert_eq!(*bottom.get_or_insert(y), y);
                    });
                },
            );
            if frame >= 31 {
                let cursor = output.platform_output.ime.unwrap().cursor_rect;
                assert!(
                    cursor.bottom() <= bottom.unwrap() && cursor.top() >= 0.,
                    "{cursor:?}"
                );
            }
        }
        assert!(text.ends_with("요구사항\n한?"));
    }

    #[test]
    fn cancel_restores_selection_and_enter_follows_commit() {
        let mut f = Field::new(5);
        let mut state = TextEdit::load_state(&f.ctx, f.id).unwrap();
        state
            .cursor
            .set_char_range(Some(CCursorRange::two(CCursor::new(2), CCursor::new(0))));
        state.store(&f.ctx, f.id);
        f.frame(vec![preedit("가")]);
        f.frame(vec![preedit("각")]);
        assert_eq!(f.text, "각");
        let mut escape = vec![key(Key::Escape)];
        route_editor_input(&f.ctx, &mut escape);
        assert_eq!(escape[0], preedit(""));
        let _ = f.ctx.run(
            RawInput {
                events: escape,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let out = show(ui, f.id, &mut f.text, 5, "");
                    assert_eq!(out.cursor_range.unwrap().as_sorted_char_range(), 0..2);
                });
            },
        );
        assert_eq!(f.text, "앞뒤");
        f.frame(vec![preedit("가")]);
        assert_eq!(f.frame(vec![commit("값"), key(Key::Enter)]), 2);
        assert_eq!(f.text, "값\n");
    }
}
