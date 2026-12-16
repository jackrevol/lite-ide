use egui::{Event, ImeEvent};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSEventModifierFlags as Flags, NSEventType};

// macOS에서 한글이 확정되면 winit은 해당 keyDown을 IME가 처리한 것으로 봅니다.
// 기호가 별도 입력으로도 전달됐는지 같은 AppKit 이벤트 안에서만 확인합니다.
#[derive(Default)]
pub(super) struct Punctuation {
    pending: Option<(usize, f64, char)>,
}

fn current_key() -> Option<(f64, char)> {
    let event = NSApplication::sharedApplication(MainThreadMarker::new()?).currentEvent()?;
    if event.r#type() != NSEventType::KeyDown
        || event
            .modifierFlags()
            .intersects(Flags::Command | Flags::Control | Flags::Option)
    {
        return None;
    }
    let text = event.characters()?.to_string();
    let [byte] = text.as_bytes() else { return None };
    byte.is_ascii_punctuation()
        .then_some((event.timestamp(), char::from(*byte)))
}

fn hangul_commit(event: &Event) -> bool {
    matches!(event, Event::Ime(ImeEvent::Commit(text)) if matches!(
        text.chars().next_back(), Some('가'..='힣' | 'ㄱ'..='ㅣ' | '\u{1100}'..='\u{11ff}')
    ))
}

impl Punctuation {
    pub(super) fn observe(&mut self, events: &mut [Event], start: usize) {
        if self.pending.is_some() || events[start..].iter().any(hangul_commit) {
            self.update(events, start, current_key());
        }
    }

    pub(super) fn update(&mut self, events: &mut [Event], start: usize, key: Option<(f64, char)>) {
        if let Some((_, time, symbol)) = self.pending {
            if key == Some((time, symbol)) && events[start..].iter().any(|event| {
                matches!(event, Event::Text(text) | Event::Ime(ImeEvent::Commit(text)) if text.contains(symbol))
            }) {
                self.pending = None;
            } else {
                self.finish(events);
            }
        }
        if let Some((time, symbol)) = key
            && let Some(offset) = events[start..].iter().position(hangul_commit)
        {
            self.pending = Some((start + offset, time, symbol));
        }
    }

    pub(super) fn finish(&mut self, events: &mut [Event]) {
        if let Some((index, _, symbol)) = self.pending.take()
            && let Some(Event::Ime(ImeEvent::Commit(text))) = events.get_mut(index)
        {
            text.push(symbol);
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
    fn commit_keeps_the_symbol_once_and_preserves_repeated_keys() {
        for symbol in ['?', '!', '.', ',', '~', ':', '/', '@'] {
            let key = Some((1., symbol));
            for extra in [
                None,
                Some(commit(&symbol.to_string())),
                Some(Event::Text(symbol.to_string())),
            ] {
                let mut fix = Punctuation::default();
                let mut events = vec![commit("한글"), Event::Ime(ImeEvent::Disabled)];
                fix.update(&mut events, 0, key);
                if let Some(event) = extra {
                    events.push(event);
                    fix.update(&mut events, 2, key);
                }
                events.push(Event::Text(symbol.to_string()));
                let start = events.len() - 1;
                fix.update(&mut events, start, Some((2., symbol)));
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
    fn ignores_complete_commits_and_unrelated_keys() {
        for (text, key) in [
            ("안녕?", Some((1., '?'))),
            ("test", Some((1., '?'))),
            ("한", None),
        ] {
            let mut events = [commit(text)];
            let mut fix = Punctuation::default();
            fix.update(&mut events, 0, key);
            fix.finish(&mut events);
            assert_eq!(events, [commit(text)]);
        }
    }
}
