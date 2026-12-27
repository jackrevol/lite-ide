use egui::{Event, ImeEvent, Key, Modifiers};
use egui_glow::egui_winit::winit::{
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplication, NSDownArrowFunctionKey, NSEndFunctionKey, NSEventModifierFlags as Flags,
    NSEventType, NSHomeFunctionKey, NSLeftArrowFunctionKey, NSResponder, NSRightArrowFunctionKey,
    NSUpArrowFunctionKey, NSView, NSWindow,
};

fn input_view(window: &Window) -> Option<&NSView> {
    MainThreadMarker::new()?;
    let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    // winit이 소유한 NSView입니다. 창을 빌린 동안 메인 스레드에서만 사용합니다.
    Some(unsafe { handle.ns_view.cast::<NSView>().as_ref() })
}

fn receives_keys(window: &NSWindow, view: &NSView) -> bool {
    let responder: &NSResponder = view;
    window.firstResponder().as_deref() == Some(responder)
}

pub(super) fn restore_keyboard(window: &Window, clicked: bool) {
    let Some(view) = input_view(window) else {
        return;
    };
    let Some(native) = view.window() else { return };
    if native.attachedSheet().is_some() {
        return;
    }
    // 전면 앱인데도 키를 받는 창이 없을 때만 직접 클릭한 창을 지정합니다.
    // 다른 앱을 비활성화하거나 별도의 대화상자에서 포커스를 가져오지 않습니다.
    if clicked && native.isVisible() && !native.isKeyWindow() {
        let app = NSApplication::sharedApplication(MainThreadMarker::from(view));
        if app.isActive() && app.keyWindow().is_none() {
            native.makeKeyWindow();
        }
    }
    if !receives_keys(&native, view) {
        native.makeFirstResponder(Some(view));
    }
}

pub(super) fn verify_hidden_keyboard(window: &Window) -> anyhow::Result<()> {
    let view = input_view(window).ok_or_else(|| anyhow::anyhow!("테스트 뷰 누락"))?;
    let native = view
        .window()
        .ok_or_else(|| anyhow::anyhow!("테스트 창 누락"))?;
    anyhow::ensure!(!native.isVisible() && !native.isKeyWindow(), "숨김 창 필요");
    // 다른 앱으로 제어가 넘어간 사이 창의 키 수신 대상이 해제된 경우를 재현합니다.
    anyhow::ensure!(
        native.makeFirstResponder(None) && !receives_keys(&native, view),
        "키 수신 대상 해제 실패"
    );
    restore_keyboard(window, true);
    anyhow::ensure!(
        receives_keys(&native, view) && !native.isKeyWindow(),
        "숨김 창 키 수신 대상 복원 실패"
    );
    Ok(())
}

// 한글 확정에 쓰인 키를 winit이 IME에서 처리한 것으로 보고 생략할 수 있습니다.
// 같은 AppKit keyDown에서 이미 전달한 숫자·기호·이동 키는 다시 보내지 않습니다.
#[derive(Default)]
pub(super) struct CommitKeys {
    pending: Option<(usize, f64, Action)>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Action {
    Symbol(char),
    Move(Key, Modifiers),
}

impl Action {
    pub(super) fn from_text(text: &str) -> Option<Self> {
        let [byte] = text.as_bytes() else { return None };
        (byte.is_ascii_digit() || byte.is_ascii_punctuation())
            .then_some(Self::Symbol(char::from(*byte)))
    }

    fn delivered(self, event: &Event) -> bool {
        match self {
            Self::Symbol(symbol) => matches!(event,
                Event::Text(text) | Event::Ime(ImeEvent::Commit(text)) if text.contains(symbol)),
            Self::Move(key, _) => matches!(event,
                Event::Key { key: got, pressed: true, .. } if *got == key),
        }
    }
}

// egui-winit은 빈 조합 문자열과 입력기 비활성화를 모두 Disabled로 전달합니다.
// 사용자가 조합을 직접 지운 경우에만 명시적인 빈 Preedit로 구분합니다.
pub(super) fn cancelled_preedit() -> bool {
    let Some(marker) = MainThreadMarker::new() else {
        return false;
    };
    let Some(event) = NSApplication::sharedApplication(marker).currentEvent() else {
        return false;
    };
    // macOS 가상 키 코드 Backspace, Escape, Forward Delete
    event.r#type() == NSEventType::KeyDown && matches!(event.keyCode(), 0x33 | 0x35 | 0x75)
}

pub(super) fn end_composition() {
    if let Some(marker) = MainThreadMarker::new()
        && let Some(context) = objc2_app_kit::NSTextInputContext::currentInputContext(marker)
    {
        context.discardMarkedText();
    }
}

fn current_key() -> Option<(f64, Action)> {
    let event = NSApplication::sharedApplication(MainThreadMarker::new()?).currentEvent()?;
    if event.r#type() != NSEventType::KeyDown {
        return None;
    }
    let flags = event.modifierFlags();
    let action = if let Some(key) = event
        .charactersIgnoringModifiers()
        .and_then(|s| s.to_string().chars().next())
        .and_then(|c| {
            [
                (NSLeftArrowFunctionKey, Key::ArrowLeft),
                (NSRightArrowFunctionKey, Key::ArrowRight),
                (NSUpArrowFunctionKey, Key::ArrowUp),
                (NSDownArrowFunctionKey, Key::ArrowDown),
                (NSHomeFunctionKey, Key::Home),
                (NSEndFunctionKey, Key::End),
            ]
            .into_iter()
            .find_map(|(code, key)| (code == u32::from(c)).then_some(key))
        }) {
        Action::Move(
            key,
            Modifiers {
                shift: flags.contains(Flags::Shift),
                alt: flags.contains(Flags::Option),
                ctrl: flags.contains(Flags::Control),
                mac_cmd: flags.contains(Flags::Command),
                command: flags.contains(Flags::Command),
            },
        )
    } else {
        if flags.intersects(Flags::Command | Flags::Control | Flags::Option) {
            return None;
        }
        Action::from_text(&event.characters()?.to_string())?
    };
    Some((event.timestamp(), action))
}

fn hangul_commit(event: &Event) -> bool {
    matches!(event, Event::Ime(ImeEvent::Commit(text))
        if text.chars().next_back().is_some_and(crate::ime::is_hangul))
}

impl CommitKeys {
    pub(super) fn observe(&mut self, events: &mut Vec<Event>, start: usize) {
        if self.pending.is_some() || events[start..].iter().any(hangul_commit) {
            self.update(events, start, current_key());
        }
    }

    pub(super) fn update(
        &mut self,
        events: &mut Vec<Event>,
        start: usize,
        key: Option<(f64, Action)>,
    ) {
        let added = events.len() - start;
        if let Some((_, time, action)) = self.pending {
            if key == Some((time, action)) && events[start..].iter().any(|e| action.delivered(e)) {
                self.pending = None;
            } else {
                self.finish(events);
            }
        }
        // 이전 이동 키가 삽입되면 새 이벤트의 시작 위치도 한 칸 밀립니다.
        let start = events.len() - added;
        self.pending = key.and_then(|(time, action)| {
            let offset = events[start..].iter().position(hangul_commit)?;
            if events[start + offset + 1..]
                .iter()
                .any(|e| action.delivered(e))
            {
                return None;
            }
            Some((start + offset, time, action))
        });
    }

    pub(super) fn finish(&mut self, events: &mut Vec<Event>) {
        if let Some((index, _, action)) = self.pending.take()
            && let Some(Event::Ime(ImeEvent::Commit(text))) = events.get_mut(index)
        {
            match action {
                Action::Symbol(symbol) => text.push(symbol),
                Action::Move(key, modifiers) => events.insert(
                    index + 1,
                    Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed: true,
                        repeat: false,
                        modifiers,
                    },
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(text: &str) -> Event {
        Event::Ime(ImeEvent::Commit(text.into()))
    }

    #[test]
    fn commit_keeps_digits_and_punctuation_once_per_key_down() {
        for symbol in "0123456789?!.,~:/@".chars() {
            let action = Action::from_text(&symbol.to_string()).expect("확정 키 누락");
            let key = Some((1., action));
            for extra in [
                None,
                Some(commit(&symbol.to_string())),
                Some(Event::Text(symbol.to_string())),
            ] {
                let mut fix = CommitKeys::default();
                let mut events = vec![commit("한글"), Event::Ime(ImeEvent::Disabled)];
                fix.update(&mut events, 0, key);
                if let Some(event) = extra {
                    events.push(event);
                    fix.update(&mut events, 2, key);
                }
                events.push(Event::Text(symbol.to_string()));
                let start = events.len() - 1;
                fix.update(&mut events, start, Some((2., action)));
                fix.finish(&mut events);
                let text: String = events
                    .iter()
                    .filter_map(|event| match event {
                        Event::Text(s) | Event::Ime(ImeEvent::Commit(s)) => Some(s.as_str()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(text, format!("한글{symbol}{symbol}"));
            }
        }
    }

    #[test]
    fn navigation_after_commit_is_sent_once_per_key_down() {
        for key in [
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::ArrowUp,
            Key::ArrowDown,
            Key::Home,
            Key::End,
        ] {
            let modifiers = Modifiers::SHIFT;
            let action = Action::Move(key, modifiers);
            let movement = Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers,
            };
            for forwarded in [false, true] {
                let mut fix = CommitKeys::default();
                let mut events = vec![commit("글")];
                fix.update(&mut events, 0, Some((1., action)));
                if forwarded {
                    events.push(movement.clone());
                    fix.update(&mut events, 1, Some((1., action)));
                }
                let start = events.len();
                events.push(movement.clone());
                fix.update(&mut events, start, Some((2., action)));
                fix.finish(&mut events);
                assert_eq!(events, [commit("글"), movement.clone(), movement.clone()]);
            }
        }
    }

    #[test]
    fn ignores_complete_commits_and_unrelated_keys() {
        for text in ["", "a", "A", "ㄱ", "글", "12", " ", "\r"] {
            assert!(Action::from_text(text).is_none());
        }
        for (text, key) in [
            ("한글1", Some((1., Action::Symbol('1')))),
            ("안녕?", Some((1., Action::Symbol('?')))),
            ("test", Some((1., Action::Symbol('?')))),
            ("한", None),
        ] {
            let mut events = vec![commit(text)];
            let mut fix = CommitKeys::default();
            fix.update(&mut events, 0, key);
            fix.finish(&mut events);
            assert_eq!(events, [commit(text)]);
        }
    }
}
