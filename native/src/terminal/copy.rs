use super::Terminal;
use vt100::Screen;

type Cell = (u16, u16);
type Selection = (Cell, Cell);

// 복사 시 줄 경계를 확인할 최근 답변만 터미널별로 보관합니다.
#[derive(Default)]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub struct Answers {
    text: String,
    streaming: Option<(String, usize)>,
}

impl Answers {
    fn append(&mut self, text: &str) {
        const LIMIT: usize = 128 * 1024;
        let text = &text[text.ceil_char_boundary(text.len().saturating_sub(LIMIT))..];
        if self.text.len() + text.len() > LIMIT {
            // 토큰이 올 때마다 버퍼 전체를 이동하지 않도록 한 번에 여유 공간을 만듭니다.
            let drop = (self.text.len() + text.len() - LIMIT).max(LIMIT / 4);
            let drop = self.text.ceil_char_boundary(drop.min(self.text.len()));
            self.text.drain(..drop);
            if let Some((_, start)) = &mut self.streaming {
                *start = start.saturating_sub(drop);
            }
        }
        self.text.push_str(text);
    }

    pub fn delta(&mut self, id: String, delta: &str) {
        if self
            .streaming
            .as_ref()
            .is_none_or(|(active, _)| active != &id)
        {
            self.append("\0");
            self.streaming = Some((id, self.text.len()));
        }
        self.append(delta);
    }

    pub fn push(&mut self, text: &str) {
        if let Some((_, start)) = self.streaming.take() {
            self.text.truncate(start);
        } else {
            self.append("\0");
        }
        self.append(text);
    }
}

impl Terminal {
    pub fn copy_text(&self, selection: Option<Selection>) -> String {
        copy(self.parser.screen(), selection, &self.answers)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Gap {
    Join,
    Space,
    Line(usize),
}

// 링크의 주소와 인라인 서식은 문맥 대조에서만 제외합니다.
// 클립보드에 들어가는 본문은 항상 실제로 선택한 셀에서 가져옵니다.
fn comparison_text(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some((before, link)) = rest.split_once("](") {
        if let Some((prefix, label)) = before.rsplit_once('[')
            && let Some((url, after)) = link.split_once(')')
            && !label.contains(['\n', '\0'])
            && !url.contains(['\n', '\0'])
        {
            out.push_str(prefix);
            out.push_str(label);
            rest = after;
        } else {
            out.push_str(before);
            out.push_str("](");
            rest = link;
        }
    }
    out.push_str(rest);
    out.retain(|c| !matches!(c, '*' | '`'));
    out
}

// 화면의 글자는 그대로 두고 양쪽 문맥이 답변에서 이어지는 경우에만 공백을 복구합니다.
// 같은 문구가 서로 다른 방식으로 줄바꿈된 경우 화면의 경계를 보존합니다.
fn boundary(source: &str, left: &str, right: &str) -> Option<Gap> {
    let left = left.trim().trim_start_matches("• ").trim();
    let right = right.trim();
    if left.is_empty() || right.is_empty() {
        return None;
    }
    for n in [18, 6] {
        let a = &left[left.char_indices().rev().nth(n - 1).map_or(0, |(i, _)| i)..];
        let b = &right[..right.char_indices().nth(n).map_or(right.len(), |(i, _)| i)];
        let mut found = None;
        for (i, _) in source.match_indices(a) {
            let tail = &source[i + a.len()..];
            let next = tail.trim_start();
            if !next.starts_with(b) {
                continue;
            }
            let gap = &tail[..tail.len() - next.len()];
            let kind = if let Some((_, indent)) = gap.rsplit_once('\n') {
                Gap::Line(indent.len())
            } else if gap.is_empty() {
                Gap::Join
            } else {
                Gap::Space
            };
            if found.is_some_and(|old| old != kind) {
                return None;
            }
            found = Some(kind);
        }
        if found.is_some() {
            return found;
        }
    }
    None
}

// 문단 첫 행이나 선택 첫 행은 앞 행의 문맥 없이도 원문과 같은 부분만 대조합니다.
fn margin(source: &str, line: &str) -> usize {
    let body = line
        .trim_start()
        .strip_prefix("• ")
        .unwrap_or(line.trim_start())
        .trim_end();
    let prefix = line
        .trim_end()
        .chars()
        .count()
        .saturating_sub(body.chars().count());
    if prefix == 0 || body.is_empty() || source.contains(line.trim_end()) {
        return 0;
    }
    let mut margin = None;
    for (pos, _) in source.match_indices(body) {
        let before = &source[..pos];
        let base = before.trim_end_matches(' ');
        let indent = if base.is_empty() || base.ends_with(['\n', '\0']) {
            before.len() - base.len()
        } else {
            0
        };
        let drop = prefix.saturating_sub(indent);
        if margin.is_some_and(|n| n != drop) {
            return 0;
        }
        margin = Some(drop);
    }
    margin.unwrap_or(0)
}

fn copy(screen: &Screen, selection: Option<Selection>, answers: &Answers) -> String {
    let (rows, cols) = screen.size();
    let full = ((0, 0), (rows.get() - 1, cols.get() - 1));
    let (mut start, end) = selection.unwrap_or(full);
    if screen
        .cell(start.0, start.1)
        .is_some_and(|c| c.is_wide_continuation())
    {
        start.1 = start.1.saturating_sub(1);
    }
    if answers.text.is_empty() {
        return if (start, end) == full {
            screen.contents()
        } else {
            screen.contents_between(start.0, start.1, end.0, end.1 + 1)
        };
    }

    // Codex TUI는 커서를 행마다 이동해 출력하므로 VT의 자동 줄바꿈 표시만으로는
    // 단락을 구분할 수 없습니다. 선택 경계 밖의 문자는 대조에만 사용합니다.
    let source = comparison_text(&answers.text);
    let mut output = String::new();
    let mut previous = String::new();
    for row in start.0..=end.0 {
        let line = screen.contents_between(row, 0, row, cols.get());
        let first = if row == start.0 { start.1 } else { 0 };
        let last = if row == end.0 { end.1 + 1 } else { cols.get() };
        let part = if first == 0 && last == cols.get() {
            std::borrow::Cow::Borrowed(line.as_str())
        } else {
            std::borrow::Cow::Owned(screen.contents_between(row, first, row, last))
        };
        let current = line.replace(['*', '`'], "");
        let wrapped = row != start.0 && screen.row_wrapped(row - 1);
        let gap = if wrapped {
            None
        } else {
            boundary(&source, &previous, &current)
        };
        let spaces = line.len() - line.trim_start_matches(' ').len();
        let skip = match gap {
            Some(Gap::Join | Gap::Space) => spaces,
            Some(Gap::Line(indent)) => spaces.saturating_sub(indent),
            None if !wrapped && previous.trim().is_empty() => margin(&source, &current),
            None => 0,
        };
        if row != start.0 && !wrapped {
            match gap {
                Some(Gap::Join | Gap::Space) => {
                    output.truncate(output.trim_end_matches(' ').len());
                    if gap == Some(Gap::Space) && !output.is_empty() && !part.trim().is_empty() {
                        output.push(' ');
                    }
                }
                _ => output.push('\n'),
            }
        }
        let skip = skip.saturating_sub(usize::from(first));
        let mut chars = part.chars();
        for _ in 0..skip {
            if !chars.as_str().starts_with([' ', '•']) {
                break;
            }
            chars.next();
        }
        output.push_str(chars.as_str());
        previous = current;
    }
    if (start, end) == full {
        output.truncate(output.trim_end_matches('\n').len());
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(lines: &[&str]) -> vt100::Parser {
        let mut p = vt100::Parser::new(12.try_into().unwrap(), 48.try_into().unwrap(), 0);
        // Codex처럼 매 행을 직접 위치시키면 터미널의 자동 줄바꿈 플래그가 없습니다.
        for (i, line) in lines.iter().enumerate() {
            p.process(format!("\x1b[{};1H{line}", i + 1).as_bytes());
        }
        p
    }

    #[test]
    fn reflows_visible_answer_and_keeps_paragraphs_code_and_lists() {
        let source = "한글 답변을 **여러 줄로** 표시합니다.\n\n두 번째 문단입니다.\n- 긴 항목은 계속 이어집니다.\n- 다음 항목\n\nfn main() {\n    print(42);\n}";
        let p = render(&[
            "• 한글 답변을 여러",
            "  줄로 표시합",
            "  니다.",
            "",
            "  두 번째 문단입니다.",
            "  - 긴 항목은 계속",
            "    이어집니다.",
            "  - 다음 항목",
            "",
            "  fn main() {",
            "      print(42);",
            "  }",
        ]);
        let mut answers = Answers::default();
        answers.push(source);
        assert_eq!(copy(p.screen(), None, &answers), source.replace("**", ""));
    }

    #[cfg(unix)]
    #[test]
    fn reverse_drag_and_copy_screen_use_the_same_visible_text() -> anyhow::Result<()> {
        use crate::terminal::Kind;
        let ctx = egui::Context::default();
        let mut cmd = portable_pty::CommandBuilder::new("/bin/sh");
        cmd.args(["-c", "read input"]);
        let mut term = Terminal::open(&std::env::temp_dir(), cmd, ctx.clone())?;
        term.answers
            .push("해당 [문서](https://example.com/hidden)를 참고하세요.");
        term.parser
            .process("• 해당 문서를\x1b[2;3H참고하세요.".as_bytes());
        term.selection = Some(((1, 12), (0, 0)));
        let frame = ctx.run(Default::default(), |ctx| {
            term.route(ctx, &egui::Event::Copy, egui::Modifiers::NONE, Kind::Codex)
                .unwrap();
        });
        let expected = "해당 문서를 참고하세요.";
        assert!(
            frame
                .platform_output
                .commands
                .iter()
                .any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(s) if s == expected))
        );
        assert_eq!(term.copy_text(None), expected);
        assert_eq!(term.text(), "• 해당 문서를\n  참고하세요.");
        Ok(())
    }

    #[test]
    fn partial_selection_only_copies_selected_cells_including_wide_characters() {
        let mut answers = Answers::default();
        answers.push("시작입니다. 중요한 부분만 선택한 뒤 나머지는 제외합니다.");
        let p = render(&[
            "• 시작입니다. 중요한",
            "  부분만 선택한 뒤",
            "  나머지는 제외합니다.",
        ]);
        assert_eq!(
            copy(p.screen(), Some(((0, 15), (1, 7))), &answers),
            "중요한 부분만"
        );
        assert_eq!(
            copy(p.screen(), Some(((1, 0), (2, 5))), &answers),
            "부분만 선택한 뒤 나머"
        );
    }

    #[test]
    fn joins_streaming_fragments_and_preserves_a_real_newline_after_completion() {
        let mut answers = Answers::default();
        let p = render(&["앞 문장", "  다음 문장"]);
        answers.delta("a".into(), "앞 문");
        answers.delta("a".into(), "장 다음 문장");
        assert_eq!(copy(p.screen(), None, &answers), "앞 문장 다음 문장");
        answers.push("앞 문장\n다음 문장");
        assert_eq!(copy(p.screen(), None, &answers), "앞 문장\n다음 문장");
        answers.push(&"긴".repeat(100000));
        assert!(answers.text.len() <= 128 * 1024);
    }

    #[test]
    fn shell_and_unmatched_output_keep_real_newlines_and_soft_wraps() {
        let mut p = vt100::Parser::new(6.try_into().unwrap(), 8.try_into().unwrap(), 0);
        p.process(b"1234567890\r\n  abc\r\n\r\n  def");
        let mut answers = Answers::default();
        for text in ["", "unrelated"] {
            answers.push(text);
            assert_eq!(
                copy(p.screen(), None, &answers),
                "1234567890\n  abc\n\n  def"
            );
        }
        assert_eq!(boundary("foo bar\nfoo\nbar", "foo", "bar"), None);
    }
}
