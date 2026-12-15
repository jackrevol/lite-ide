use super::*;

#[derive(Default)]
pub struct Search {
    pub query: String,
    pub current: usize,
    pub count: usize,
    pub focused: bool,
    last: Option<(u64, u16, u16)>,
}

// 문자 인덱스 대신 실제 셀 범위를 보관해 한글과 자동 줄바꿈도 선택할 수 있게 합니다.
fn matches(screen: &mut vt100::Screen, query: &str) -> Vec<(usize, usize)> {
    let mut hits = vec![];
    if query.is_empty() {
        return hits;
    }
    let query = query.to_lowercase();
    let (height, width) = screen.size();
    let width = width.get() as usize;
    let height = height.get() as usize;
    let old = screen.scrollback();
    let history = screen.scrollback_len();
    let mut text = String::new();
    let mut positions = Vec::new();
    let mut top = 0;
    loop {
        let offset = history - top;
        screen.set_scrollback(offset);
        let rows = if offset == 0 {
            height
        } else {
            offset.min(height)
        };
        for r in 0..rows {
            let row = r as u16;
            for c in 0..width {
                let Some(cell) = screen.cell(row, c as u16) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let start = (top + r) * width + c;
                if cell.has_contents() {
                    text.extend(cell.contents().chars().flat_map(char::to_lowercase));
                } else {
                    text.push(' ');
                }
                positions.resize(text.len(), (start, start + usize::from(cell.is_wide())));
            }
            if !screen.row_wrapped(row) || top + r + 1 == history + height {
                for (index, _) in text.trim_end().match_indices(&query) {
                    hits.push((positions[index].0, positions[index + query.len() - 1].1));
                }
                text.clear();
                positions.clear();
            }
        }
        if offset == 0 {
            break;
        }
        top += rows;
    }
    screen.set_scrollback(old);
    hits
}

impl Terminal {
    pub fn search(&mut self, search: &mut Search, changed: bool, direction: isize) {
        let screen = self.parser.screen_mut();
        let (height, width) = screen.size();
        let revision = (self.packets, height.get(), width.get());
        if !changed && direction == 0 && search.last == Some(revision) {
            return;
        }
        search.last = Some(revision);
        let found = matches(screen, &search.query);
        search.count = found.len();
        self.selection = None;
        if found.is_empty() {
            search.current = 0;
            return;
        }
        let index = if changed || search.current == 0 {
            0
        } else {
            (search.current as isize - 1 + direction).rem_euclid(found.len() as isize) as usize
        };
        search.current = index + 1;
        let (start, end) = found[index];
        let width = width.get() as usize;
        let history = screen.scrollback_len();
        let top = (start / width).saturating_sub(2).min(history);
        screen.set_scrollback(history - top);
        let pos = |n: usize| {
            (
                ((n / width - top).min(height.get() as usize - 1)) as u16,
                (n % width) as u16,
            )
        };
        self.selection = Some((pos(start), pos(end)));
    }

    pub fn clear_search(&mut self) {
        self.selection = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_search_uses_cells_and_wrapped_rows() {
        let mut parser = Parser::new(3.try_into().unwrap(), 8.try_into().unwrap(), 20);
        parser.process("ab한글CdEF\r\nTest tESt\r\nmore\r\nend".as_bytes());
        let s = parser.screen_mut();
        s.set_scrollback(1);
        assert_eq!(matches(s, "한글cdef"), vec![(2, 9)]);
        assert_eq!(matches(s, "test"), vec![(16, 19), (21, 24)]);
        assert!(matches(s, "efTest").is_empty());
        assert_eq!(s.scrollback(), 1);
    }
}
