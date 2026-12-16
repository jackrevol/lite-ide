use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use vt100::Screen;

// PTY에 쓴 글자가 그려지기 전까지 화면에서만 보존합니다. 터미널 버퍼를
// 직접 수정하거나 이 문자열을 다시 보내지 않습니다.
#[derive(Default)]
pub(super) struct Echo {
    text: String,
    anchor: (u16, u16),
    before_move: Option<String>,
}

impl Echo {
    pub fn clear(&mut self) {
        self.text.clear();
        self.before_move = None;
    }

    fn suffix(&self, screen: &Screen) -> String {
        let (row, col) = self.anchor;
        screen.contents_between(row, col, row, screen.size().1.get())
    }

    pub fn move_cursor(&mut self, screen: &Screen) {
        // 확정 후 왼쪽으로 이동하면 실제 커서가 원래 위치로 돌아올 수도 있습니다.
        // 이 경우 다른 줄의 출력이 아니라 입력 줄의 변경으로 반영 여부를 확인합니다.
        if !self.text.is_empty() && self.before_move.is_none() {
            self.before_move = Some(self.suffix(screen));
        }
    }

    pub fn sent(&mut self, screen: &Screen, text: &str, commit: bool) {
        if self.before_move.is_some() {
            return;
        }
        let hangul = commit
            && text
                .chars()
                .any(|ch| matches!(ch, '가'..='힣' | 'ㄱ'..='ㅣ' | '\u{1100}'..='\u{11ff}'));
        if !hangul && self.text.is_empty() {
            return;
        }
        // 화면이 한 줄 이상 밀리면 새 삽입 위치는 터미널이 결정합니다.
        if self.text.width() + text.width() > usize::from(screen.size().1.get())
            || text.chars().any(char::is_control)
        {
            self.clear();
            return;
        }
        self.anchor = screen.cursor_position();
        self.text.push_str(text);
    }

    pub fn sync(&mut self, screen: &Screen) {
        if self.text.is_empty() {
            return;
        }
        let (row, mut col) = self.anchor;
        let (y, x) = screen.cursor_position();
        if y != row
            || x < col
            || screen.scrollback() != 0
            || self
                .before_move
                .as_ref()
                .is_some_and(|old| self.suffix(screen) != *old)
        {
            self.clear();
            return;
        }
        if x == col {
            return;
        }
        // 한 번의 출력으로 일부 글자만 확인된 경우 나머지는 계속 표시합니다.
        let mut bytes = 0;
        for ch in self.text.chars() {
            if col >= x {
                break;
            }
            let Some(cell) = screen.cell(row, col) else {
                break;
            };
            if !cell.contents().starts_with(ch) && !(ch == ' ' && !cell.has_contents()) {
                break;
            }
            bytes += ch.len_utf8();
            col += ch.width().unwrap_or(1) as u16;
        }
        if col != x || bytes == self.text.len() {
            self.clear();
        } else {
            self.text.drain(..bytes);
            self.anchor = (y, x);
        }
    }

    pub fn preview(&self) -> &str {
        &self.text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_caret_after_symbols_until_partial_echo_catches_up() {
        for separate in [true, false] {
            let mut echo = Echo::default();
            let mut p = vt100::Parser::default();
            p.process("앞뒤\x1b[2D".as_bytes());
            if separate {
                echo.sent(p.screen(), "한", true);
                echo.sent(p.screen(), "?", false);
            } else {
                echo.sent(p.screen(), "한?", true);
            }
            echo.sync(p.screen());
            assert_eq!(echo.text, "한?");
            p.process("한".as_bytes());
            echo.sync(p.screen());
            assert_eq!(echo.text, "?");
            p.process("?뒤\x1b[2D".as_bytes());
            echo.sync(p.screen());
            assert_eq!(echo.text, "");
            assert_eq!(p.screen().contents(), "앞한?뒤");
        }
    }

    #[test]
    fn accepts_cursor_motion_only_after_the_input_line_changes() {
        let mut p = vt100::Parser::default();
        let mut echo = Echo::default();
        p.process("앞뒤\x1b[2D".as_bytes());
        echo.sent(p.screen(), "한", true);
        echo.move_cursor(p.screen());
        p.process(b"\x1b7\x1b[2;1Hupdate\x1b8");
        echo.sync(p.screen());
        assert_eq!(echo.preview(), "한");
        p.process("\r앞한뒤\x1b[4D".as_bytes());
        echo.sync(p.screen());
        assert!(echo.preview().is_empty());
        assert_eq!(p.screen().cursor_position(), (0, 2));
        echo.sent(p.screen(), "글", true);
        p.process(b"\r\n");
        echo.sync(p.screen());
        assert!(echo.preview().is_empty());
    }
}
