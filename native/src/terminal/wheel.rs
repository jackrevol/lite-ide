use egui::{Event, MouseWheelUnit};
use std::io::{self, Write};
use vt100::{MouseProtocolEncoding, MouseProtocolMode, Screen};

#[derive(Default)]
pub(super) struct Wheel {
    remainder: f32,
    alternate: bool,
}

impl Wheel {
    pub(super) fn steps(&mut self, events: &[Event], line_height: f32, alternate: bool) -> isize {
        if self.alternate != alternate {
            self.remainder = 0.;
            self.alternate = alternate;
        }
        // egui의 패널용 가속을 거치기 전 휠 한 칸과 트랙패드 한 줄을 구분합니다.
        let mut steps = 0;
        for event in events {
            let Event::MouseWheel {
                unit,
                delta,
                modifiers,
            } = event
            else {
                continue;
            };
            if modifiers.shift || delta.y == 0. {
                continue;
            }
            if self.remainder * delta.y < 0. {
                self.remainder = 0.;
            }
            self.remainder += match unit {
                MouseWheelUnit::Point => delta.y,
                MouseWheelUnit::Line | MouseWheelUnit::Page => delta.y * line_height,
            };
            steps += (self.remainder / line_height).trunc() as isize;
            self.remainder %= line_height;
        }
        steps
    }
}

// 대체 화면에서는 대화 기록을 Codex가 관리합니다. 마우스 입력을 요청한
// 프로그램에만 휠 신호를 보내고, 키보드의 Page Up/Down과 분리합니다.
pub(super) fn report(
    screen: &Screen,
    writer: &mut dyn Write,
    row: u16,
    col: u16,
    steps: isize,
) -> io::Result<()> {
    if screen.mouse_protocol_mode() == MouseProtocolMode::None || steps == 0 {
        return Ok(());
    }
    let button = if steps > 0 { 64 } else { 65 };
    let packet = match screen.mouse_protocol_encoding() {
        MouseProtocolEncoding::Sgr => {
            format!("\x1b[<{button};{};{}M", col + 1, row + 1).into_bytes()
        }
        MouseProtocolEncoding::Utf8 => {
            let coord = |n: u16| char::from_u32(u32::from(n) + 33).unwrap();
            format!(
                "\x1b[M{}{}{}",
                char::from(button + 32),
                coord(col),
                coord(row)
            )
            .into_bytes()
        }
        MouseProtocolEncoding::Default => {
            if col > 222 || row > 222 {
                return Ok(());
            }
            vec![
                0x1b,
                b'[',
                b'M',
                button + 32,
                col as u8 + 33,
                row as u8 + 33,
            ]
        }
    };
    // 큰 관성 입력도 한 프레임에 PTY로 보내는 양은 제한합니다.
    writer.write_all(&packet.repeat(steps.unsigned_abs().min(64)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, vec2};

    fn wheel(unit: MouseWheelUnit, dy: f32) -> Event {
        Event::MouseWheel {
            unit,
            delta: vec2(0., dy),
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn one_notch_or_cell_height_per_row_in_both_buffers() {
        for alternate in [false, true] {
            let mut w = Wheel::default();
            let mut input = |unit, y| w.steps(&[wheel(unit, y)], 20., alternate);
            assert_eq!(input(MouseWheelUnit::Line, 1.), 1);
            assert_eq!(input(MouseWheelUnit::Line, -1.), -1);
            assert_eq!(input(MouseWheelUnit::Point, 19.), 0);
            assert_eq!(input(MouseWheelUnit::Point, 1.), 1);
            assert_eq!(input(MouseWheelUnit::Point, 61.), 3);
            assert_eq!(input(MouseWheelUnit::Point, -20.), -1);
        }
    }

    #[test]
    fn fractional_motion_does_not_depend_on_frame_rate_or_leak_between_buffers() {
        for count in [1, 4, 16, 320, 640] {
            let mut w = Wheel::default();
            let event = wheel(MouseWheelUnit::Point, 320. / count as f32);
            let total: isize = (0..count)
                .map(|_| w.steps(std::slice::from_ref(&event), 20., true))
                .sum();
            assert_eq!(total, 16);
            assert_eq!(w.steps(&[wheel(MouseWheelUnit::Point, 19.)], 20., true), 0);
            assert_eq!(w.steps(&[wheel(MouseWheelUnit::Point, 1.)], 20., false), 0);
        }
    }

    #[test]
    fn codex_receives_sgr_wheel_reports_at_the_pointer_and_no_page_keys() -> io::Result<()> {
        let mut p = vt100::Parser::default();
        let mut bytes = Vec::new();
        p.process(b"\x1b[?1049h\x1b[?1007l\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h");
        assert!(p.screen().alternate_screen());
        report(p.screen(), &mut bytes, 6, 17, 1)?;
        assert_eq!(bytes, b"\x1b[<64;18;7M");
        bytes.clear();
        report(p.screen(), &mut bytes, 0, 0, -2)?;
        assert_eq!(bytes, b"\x1b[<65;1;1M\x1b[<65;1;1M");
        p.process(b"\x1b[?1003l\x1b[?1002l\x1b[?1000l");
        bytes.clear();
        report(p.screen(), &mut bytes, 6, 17, 1)?;
        assert!(bytes.is_empty());
        Ok(())
    }
}
