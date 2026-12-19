//! Multi-line input buffer with a character cursor.

/// Editable multi-line text with a cursor measured in characters.
#[derive(Debug, Default, Clone)]
pub struct Input {
    chars: Vec<char>,
    cursor: usize,
}

impl Input {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn chars(&self) -> &[char] {
        &self.chars
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Text before the cursor.
    pub fn prefix(&self) -> String {
        self.chars[..self.cursor].iter().collect()
    }

    /// Remove and return everything.
    pub fn take(&mut self) -> String {
        self.cursor = 0;
        self.chars.drain(..).collect()
    }

    pub fn clear(&mut self) {
        self.chars.clear();
        self.cursor = 0;
    }

    pub fn insert_char(&mut self, ch: char) {
        self.chars.insert(self.cursor, ch);
        self.cursor += 1;
    }

    pub fn insert_str(&mut self, text: &str) {
        for ch in text.chars() {
            self.insert_char(ch);
        }
    }

    pub fn newline(&mut self) {
        self.insert_char('\n');
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.chars.remove(self.cursor);
        }
    }

    pub fn delete(&mut self) {
        if self.cursor < self.chars.len() {
            self.chars.remove(self.cursor);
        }
    }

    pub fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn right(&mut self) {
        if self.cursor < self.chars.len() {
            self.cursor += 1;
        }
    }

    /// Move to the start of the current line.
    pub fn home(&mut self) {
        while self.cursor > 0 && self.chars[self.cursor - 1] != '\n' {
            self.cursor -= 1;
        }
    }

    /// Move to the end of the current line.
    pub fn end(&mut self) {
        while self.cursor < self.chars.len() && self.chars[self.cursor] != '\n' {
            self.cursor += 1;
        }
    }

    /// Move one line up, keeping the column when possible.
    pub fn up(&mut self) {
        let line_start = self.line_start();
        if line_start == 0 {
            return;
        }
        let column = self.cursor - line_start;
        let previous_end = line_start - 1;
        let previous_start = self.chars[..previous_end]
            .iter()
            .rposition(|&ch| ch == '\n')
            .map(|index| index + 1)
            .unwrap_or(0);
        self.cursor = previous_start + column.min(previous_end - previous_start);
    }

    /// Move one line down, keeping the column when possible.
    pub fn down(&mut self) {
        let line_start = self.line_start();
        let column = self.cursor - line_start;
        let line_end = self.line_end();
        if line_end >= self.chars.len() {
            return;
        }
        let next_start = line_end + 1;
        let next_end = self.chars[next_start..]
            .iter()
            .position(|&ch| ch == '\n')
            .map(|index| next_start + index)
            .unwrap_or(self.chars.len());
        self.cursor = next_start + column.min(next_end - next_start);
    }

    fn line_start(&self) -> usize {
        self.chars[..self.cursor]
            .iter()
            .rposition(|&ch| ch == '\n')
            .map(|index| index + 1)
            .unwrap_or(0)
    }

    fn line_end(&self) -> usize {
        self.chars[self.cursor..]
            .iter()
            .position(|&ch| ch == '\n')
            .map(|index| self.cursor + index)
            .unwrap_or(self.chars.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserts_and_deletes() {
        let mut input = Input::new();
        input.insert_str("hello");
        input.left();
        input.left();
        input.backspace();
        assert_eq!(input.text(), "helo");
        input.delete();
        assert_eq!(input.text(), "heo");
    }

    #[test]
    fn home_and_end_are_line_aware() {
        let mut input = Input::new();
        input.insert_str("first\nsecond");
        input.home();
        assert_eq!(input.cursor(), 6);
        input.end();
        assert_eq!(input.cursor(), 12);
    }

    #[test]
    fn up_and_down_keep_the_column() {
        let mut input = Input::new();
        input.insert_str("abc\ndefgh");
        input.up();
        assert_eq!(input.cursor(), 3);
        input.down();
        assert_eq!(input.cursor(), 7);
    }

    #[test]
    fn take_resets_the_buffer() {
        let mut input = Input::new();
        input.insert_str("hi");
        assert_eq!(input.take(), "hi");
        assert!(input.is_empty());
        assert_eq!(input.cursor(), 0);
    }

    #[test]
    fn prefix_stops_at_the_cursor() {
        let mut input = Input::new();
        input.insert_str("abc");
        input.left();
        assert_eq!(input.prefix(), "ab");
    }
}
