// macOS 기본 두벌식이 선택된 경우 libhangul로 직접 조합합니다.
// macOS 입력 소스 선택과 단축키, 숫자, 기호 처리는 원래 경로에 남겨 둡니다.
use egui::{Event, ImeEvent, Key};
use std::ffi::{c_char, c_void};
use std::ptr::NonNull;

unsafe extern "C" {
    fn hangul_ic_new(keyboard: *const c_char) -> *mut c_void;
    fn hangul_ic_delete(ic: *mut c_void);
    fn hangul_ic_process(ic: *mut c_void, ascii: i32) -> bool;
    fn hangul_ic_reset(ic: *mut c_void);
    fn hangul_ic_backspace(ic: *mut c_void) -> bool;
    fn hangul_ic_is_empty(ic: *mut c_void) -> bool;
    fn hangul_ic_get_preedit_string(ic: *mut c_void) -> *const u32;
    fn hangul_ic_get_commit_string(ic: *mut c_void) -> *const u32;
    fn hangul_ic_flush(ic: *mut c_void) -> *const u32;
}

#[derive(Clone, Copy, PartialEq)]
pub enum Source {
    Korean,
    Latin,
    System,
}

// 시스템 조합을 끈 창에서도 전환 직후의 실제 입력 소스를 읽습니다.
// NSTextInputContext는 활성 편집기가 없으면 nil일 수 있습니다.
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn TISCopyCurrentKeyboardInputSource() -> *const c_void;
    static kTISPropertyInputSourceID: *const c_void;
    fn TISGetInputSourceProperty(source: *const c_void, key: *const c_void) -> *const c_void;
    fn CFStringGetCString(
        value: *const c_void,
        buffer: *mut c_char,
        length: isize,
        encoding: u32,
    ) -> bool;
    fn CFRelease(value: *const c_void);
}

pub fn source() -> Source {
    // Text Input Sources API는 메인 스레드에서만 사용합니다.
    if objc2::MainThreadMarker::new().is_none() {
        return Source::System;
    }
    const UTF8: u32 = 0x08000100;
    let mut buf = [0; 128];
    unsafe {
        let current = TISCopyCurrentKeyboardInputSource();
        if current.is_null() {
            return Source::System;
        }
        let id = TISGetInputSourceProperty(current, kTISPropertyInputSourceID);
        let valid =
            !id.is_null() && CFStringGetCString(id, buf.as_mut_ptr(), buf.len() as isize, UTF8);
        CFRelease(current);
        if !valid {
            return Source::System;
        }
        match std::ffi::CStr::from_ptr(buf.as_ptr()).to_bytes() {
            b"com.apple.inputmethod.Korean.2SetKorean" => Source::Korean,
            b"com.apple.keylayout.ABC" | b"com.apple.keylayout.US" => Source::Latin,
            _ => Source::System,
        }
    }
}

// libhangul이 소유하는 NUL 종료 UCS-4 문자열은 다음 호출 전에 복사합니다.
unsafe fn copy_text(mut ptr: *const u32) -> String {
    let mut text = String::new();
    while !ptr.is_null() && unsafe { *ptr } != 0 {
        text.push(char::from_u32(unsafe { *ptr }).unwrap_or(char::REPLACEMENT_CHARACTER));
        ptr = unsafe { ptr.add(1) };
    }
    text
}

pub struct Composer {
    ic: NonNull<c_void>,
    pub active: bool,
}

impl Drop for Composer {
    fn drop(&mut self) {
        unsafe { hangul_ic_delete(self.ic.as_ptr()) }
    }
}

impl Composer {
    pub fn new() -> anyhow::Result<Self> {
        let ic = NonNull::new(unsafe { hangul_ic_new(c"2".as_ptr()) })
            .ok_or_else(|| anyhow::anyhow!("두벌식 입력기를 초기화할 수 없습니다."))?;
        Ok(Self { ic, active: false })
    }

    pub fn reset(&mut self) {
        unsafe { hangul_ic_reset(self.ic.as_ptr()) }
    }

    pub fn flush(&mut self, events: &mut Vec<Event>, start: usize) {
        let ic = self.ic.as_ptr();
        if !unsafe { hangul_ic_is_empty(ic) } {
            let text = unsafe { copy_text(hangul_ic_flush(ic)) };
            events.insert(start, Event::Ime(ImeEvent::Commit(text)));
        }
    }

    // start 이후는 하나의 keyDown에서 만들어진 Key와 Text입니다.
    // 직접 조합한 경우만 두 이벤트를 함께 대체합니다.
    pub fn key_down(&mut self, events: &mut Vec<Event>, start: usize, source: Source) {
        if start == events.len() && source == Source::Korean {
            // Shift 단독 입력은 조합을 끊지 않습니다.
            return;
        }
        let ic = self.ic.as_ptr();
        if source == Source::Korean
            && let Some(Event::Key {
                physical_key: Some(key),
                modifiers,
                pressed: true,
                ..
            }) = events.get(start)
            && !(modifiers.command || modifiers.mac_cmd || modifiers.ctrl || modifiers.alt)
        {
            let handled = match key {
                Key::Backspace => unsafe { hangul_ic_backspace(ic) },
                Key::Escape if !unsafe { hangul_ic_is_empty(ic) } => {
                    self.reset();
                    events.truncate(start);
                    events.push(Event::Ime(ImeEvent::Preedit(String::new())));
                    return;
                }
                _ => {
                    let name = key.name().as_bytes();
                    if let [ch] = name
                        && ch.is_ascii_alphabetic()
                    {
                        let ascii = if modifiers.shift {
                            ch.to_ascii_uppercase()
                        } else {
                            ch.to_ascii_lowercase()
                        };
                        unsafe { hangul_ic_process(ic, i32::from(ascii)) }
                    } else {
                        false
                    }
                }
            };
            if handled {
                events.truncate(start);
                let commit = unsafe { copy_text(hangul_ic_get_commit_string(ic)) };
                if !commit.is_empty() {
                    events.push(Event::Ime(ImeEvent::Commit(commit)));
                }
                let preview = unsafe { copy_text(hangul_ic_get_preedit_string(ic)) };
                events.push(Event::Ime(ImeEvent::Preedit(preview)));
                return;
            }
        }
        self.flush(events, start);
    }
}

pub fn sample(events: &mut Vec<Event>, keys: &[Key]) -> anyhow::Result<()> {
    let mut engine = Composer::new()?;
    for &key in keys {
        press(&mut engine, events, key, Default::default(), Source::Korean);
    }
    Ok(())
}

fn press(
    engine: &mut Composer,
    events: &mut Vec<Event>,
    key: Key,
    modifiers: egui::Modifiers,
    source: Source,
) {
    let start = events.len();
    events.push(Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    });
    if key.name().len() == 1 {
        events.push(Event::Text(key.name().to_ascii_lowercase()));
    }
    engine.key_down(events, start, source);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Modifiers;

    #[test]
    fn numbers_and_punctuation_follow_commit_once() {
        let mut events = vec![];
        sample(
            &mut events,
            &[Key::G, Key::K, Key::S, Key::R, Key::M, Key::F, Key::Num0],
        )
        .unwrap();
        let text: String = events
            .iter()
            .filter_map(|e| match e {
                Event::Ime(ImeEvent::Commit(s)) | Event::Text(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "한글0");
        let mut ic = Composer::new().unwrap();
        for key in [Key::R, Key::K, Key::S, Key::K] {
            press(&mut ic, &mut events, key, Modifiers::NONE, Source::Korean);
        }
        assert!(
            matches!(&events[events.len()-2..], [Event::Ime(ImeEvent::Commit(c)),Event::Ime(ImeEvent::Preedit(p))] if c=="가" && p=="나")
        );
        let start = events.len();
        events.push(Event::Text("!".into()));
        ic.key_down(&mut events, start, Source::Korean);
        assert!(
            matches!(&events[start..], [Event::Ime(ImeEvent::Commit(c)),Event::Text(t)] if c=="나" && t=="!")
        );
    }

    #[test]
    fn edit_then_switch_or_use_shortcut() {
        let mut ic = Composer::new().unwrap();
        let mut events = vec![];
        for key in [Key::G, Key::K, Key::S, Key::Backspace] {
            press(&mut ic, &mut events, key, Modifiers::NONE, Source::Korean);
        }
        assert!(matches!(events.last(),Some(Event::Ime(ImeEvent::Preedit(s))) if s=="하"));
        press(&mut ic, &mut events, Key::A, Modifiers::NONE, Source::Latin);
        assert!(
            matches!(&events[events.len()-3..], [Event::Ime(ImeEvent::Commit(c)), Event::Key{..}, Event::Text(t)] if c=="하" && t=="a")
        );
        press(
            &mut ic,
            &mut events,
            Key::R,
            Modifiers::SHIFT,
            Source::Korean,
        );
        press(
            &mut ic,
            &mut events,
            Key::C,
            Modifiers::COMMAND,
            Source::Korean,
        );
        assert!(
            matches!(&events[events.len()-3..], [Event::Ime(ImeEvent::Commit(c)), Event::Key{key:Key::C,..}, ..] if c=="ㄲ")
        );
    }
}
