// 입력기 후보나 제어 문자를 포커스 이동만으로 터미널에 쓰지 않습니다.
pub fn is_hangul(c: char) -> bool {
    matches!(c,
        '가'..='힣' | 'ㄱ'..='ㅣ' | '\u{1100}'..='\u{11ff}' | '\u{a960}'..='\u{a97f}' | '\u{d7b0}'..='\u{d7ff}'
    )
}

pub fn hangul(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_hangul)
}

#[derive(Default)]
pub struct Handoff {
    committed: Option<String>,
    pub reset: bool,
}

impl Handoff {
    pub fn finish(&mut self, text: String) {
        if hangul(&text) {
            self.committed = Some(text);
            self.reset = true;
        }
    }

    // 전환 전에 이미 반영한 조합의 종료 신호만 소비합니다. 새 조합이나 키가
    // 시작되면 같은 글자를 연달아 입력해도 두 번째 글자를 그대로 전달합니다.
    pub fn accept(&mut self, event: &egui::Event) -> bool {
        use egui::{Event, ImeEvent};
        if self.committed.is_none() {
            return true;
        }
        match event {
            Event::Ime(ImeEvent::Commit(text)) if !text.is_empty() => {
                return self.committed.take().as_ref() != Some(text);
            }
            Event::Ime(ImeEvent::Preedit(s)) if !s.is_empty() => self.committed = None,
            Event::Ime(ImeEvent::Enabled)
            | Event::Key { pressed: true, .. }
            | Event::Text(_)
            | Event::Paste(_)
            | Event::Cut => self.committed = None,
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, ImeEvent};

    #[test]
    fn late_commit_is_consumed_once_and_a_new_syllable_is_independent() {
        let mut handoff = Handoff::default();
        let commit = Event::Ime(ImeEvent::Commit("글".into()));
        handoff.finish("글".into());
        assert!(handoff.accept(&Event::Ime(ImeEvent::Disabled)));
        assert!(!handoff.accept(&commit));
        assert!(handoff.accept(&commit));
        handoff.finish("글".into());
        assert!(handoff.accept(&Event::Ime(ImeEvent::Preedit("ㄱ".into()))));
        assert!(handoff.accept(&commit));
        handoff.finish("글".into());
        assert!(handoff.accept(&Event::Text("hello".into())));
        assert!(handoff.accept(&commit));
    }
}
