//! Display-width aware line wrapping.
//!
//! Widths come from ratatui's `Span::width`, which uses unicode-width, so CJK
//! and other wide characters are measured correctly and no string is ever
//! sliced by bytes.

use ratatui::text::Span;

/// Wrap `text` to `width` terminal cells, preserving explicit newlines.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return text.split('\n').map(str::to_string).collect();
    }
    let mut out = Vec::new();
    for logical in text.split('\n') {
        wrap_line(logical, width, &mut out);
    }
    out
}

fn wrap_line(line: &str, width: usize, out: &mut Vec<String>) {
    if line.is_empty() {
        out.push(String::new());
        return;
    }
    let mut current = String::new();
    let mut current_width = 0usize;
    for token in tokenize(line) {
        let token_width = Span::raw(token).width();
        let is_space = token.chars().all(|ch| ch == ' ' || ch == '\t');
        if is_space {
            if current.is_empty() {
                continue;
            }
            current.push_str(token);
            current_width += token_width;
            continue;
        }
        if current_width + token_width <= width {
            current.push_str(token);
            current_width += token_width;
            continue;
        }
        if !current.trim().is_empty() {
            out.push(current.trim_end().to_string());
        }
        current.clear();
        current_width = 0;
        if token_width <= width {
            current.push_str(token);
            current_width = token_width;
            continue;
        }
        // A single word is wider than the line: hard-break it by characters.
        for ch in token.chars() {
            let ch_width = char_width(ch);
            if current_width + ch_width > width && !current.is_empty() {
                out.push(std::mem::take(&mut current));
                current_width = 0;
            }
            current.push(ch);
            current_width += ch_width;
        }
    }
    out.push(current.trim_end().to_string());
}

/// Split a line into runs of spaces and runs of non-spaces.
pub(crate) fn tokenize(line: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start = 0usize;
    let mut previous: Option<bool> = None;
    for (index, ch) in line.char_indices() {
        let space = ch == ' ' || ch == '\t';
        match previous {
            None => previous = Some(space),
            Some(was_space) if was_space != space => {
                tokens.push(&line[start..index]);
                start = index;
                previous = Some(space);
            }
            _ => {}
        }
    }
    if start < line.len() {
        tokens.push(&line[start..]);
    }
    tokens
}

pub(crate) fn char_width(ch: char) -> usize {
    let mut buffer = [0u8; 4];
    let text: &str = ch.encode_utf8(&mut buffer);
    Span::raw(text).width()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_short_lines() {
        assert_eq!(wrap("hello", 10), vec!["hello"]);
    }

    #[test]
    fn breaks_at_spaces() {
        assert_eq!(wrap("hello world", 5), vec!["hello", "world"]);
        assert_eq!(wrap("one two three", 7), vec!["one two", "three"]);
    }

    #[test]
    fn hard_breaks_long_words() {
        assert_eq!(wrap("abcdefgh", 3), vec!["abc", "def", "gh"]);
    }

    #[test]
    fn wide_characters_count_double() {
        assert_eq!(wrap("你好世界", 4), vec!["你好", "世界"]);
    }

    #[test]
    fn preserves_explicit_newlines() {
        assert_eq!(wrap("a\n\nb", 5), vec!["a", "", "b"]);
    }

    #[test]
    fn empty_text_is_one_empty_line() {
        assert_eq!(wrap("", 5), vec![""]);
    }
}
