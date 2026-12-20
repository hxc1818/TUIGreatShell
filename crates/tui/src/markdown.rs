//! Lightweight markdown styling for assistant transcript text.
//!
//! This is deliberately small and dependency-free. It recognizes fenced code
//! blocks, headings, blockquotes, horizontal rules, bullet and numbered list
//! markers, inline code and bold spans. Incomplete markup is kept as plain
//! text, so partially streamed output always renders sensibly.

use ratatui::text::Span;

use crate::wrap::{char_width, tokenize};

/// Visual role of a run of markdown text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdStyle {
    Plain,
    Bold,
    Code,
    Heading,
    Quote,
    Rule,
    Marker,
    Fence,
    CodeBlock,
}

/// A piece of one logical line with a single style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdSpan {
    pub text: String,
    pub style: MdStyle,
}

impl MdSpan {
    fn new(text: impl Into<String>, style: MdStyle) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }
}

/// A styled run inside a wrapped line, as byte offsets into its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StyleRun {
    pub start: usize,
    pub end: usize,
    pub style: MdStyle,
}

/// One wrapped display line: plain text plus style runs covering it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StyledLine {
    pub text: String,
    pub runs: Vec<StyleRun>,
}

impl StyledLine {
    /// A line with no markdown styling.
    pub fn plain(text: impl Into<String>) -> Self {
        let text = text.into();
        let end = text.len();
        let runs = if end == 0 {
            Vec::new()
        } else {
            vec![StyleRun {
                start: 0,
                end,
                style: MdStyle::Plain,
            }]
        };
        Self { text, runs }
    }

    fn push_text(&mut self, text: &str, style: MdStyle) {
        if text.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(text);
        let end = self.text.len();
        if let Some(last) = self.runs.last_mut() {
            if last.style == style && last.end == start {
                last.end = end;
                return;
            }
        }
        self.runs.push(StyleRun { start, end, style });
    }

    fn trim_end(&mut self) {
        let len = self.text.trim_end_matches(' ').len();
        if len == self.text.len() {
            return;
        }
        self.text.truncate(len);
        while self.runs.last().is_some_and(|run| run.start >= len) {
            self.runs.pop();
        }
        if let Some(last) = self.runs.last_mut() {
            last.end = last.end.min(len);
        }
    }
}

/// Parse markdown text into logical lines of styled spans.
///
/// Fence state carries across lines; an unclosed fence styles the rest of the
/// text as code, which is what streaming output should look like.
pub fn parse_lines(text: &str) -> Vec<Vec<MdSpan>> {
    let mut lines = Vec::new();
    let mut in_fence = false;
    for raw in text.split('\n') {
        let trimmed = raw.trim_start();
        if trimmed.starts_with("```") {
            if in_fence {
                in_fence = false;
                lines.push(vec![MdSpan::new("╰─", MdStyle::Fence)]);
            } else {
                in_fence = true;
                let language = trimmed.trim_start_matches('`').trim();
                let label = if language.is_empty() {
                    "╭─".to_string()
                } else {
                    format!("╭─ {language}")
                };
                lines.push(vec![MdSpan::new(label, MdStyle::Fence)]);
            }
            continue;
        }
        if in_fence {
            lines.push(vec![MdSpan::new(raw, MdStyle::CodeBlock)]);
        } else {
            lines.push(styled_line(raw));
        }
    }
    lines
}

/// Style one logical line that is not inside a fenced code block.
fn styled_line(line: &str) -> Vec<MdSpan> {
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];

    if is_rule(trimmed) {
        return vec![MdSpan::new(line, MdStyle::Rule)];
    }

    let hashes = trimmed.chars().take_while(|&ch| ch == '#').count();
    if (1..=6).contains(&hashes) {
        let rest = &trimmed[hashes..];
        if rest.is_empty() || rest.starts_with(' ') {
            return vec![MdSpan::new(line, MdStyle::Heading)];
        }
    }

    if let Some(rest) = trimmed.strip_prefix('>') {
        let mut spans = indent_spans(indent);
        spans.push(MdSpan::new(">", MdStyle::Marker));
        spans.extend(inline(rest, MdStyle::Quote));
        return spans;
    }

    if let Some((marker, rest)) = list_prefix(trimmed) {
        let mut spans = indent_spans(indent);
        spans.push(MdSpan::new(marker, MdStyle::Marker));
        spans.extend(inline(rest, MdStyle::Plain));
        return spans;
    }

    inline(line, MdStyle::Plain)
}

fn indent_spans(indent: &str) -> Vec<MdSpan> {
    if indent.is_empty() {
        Vec::new()
    } else {
        vec![MdSpan::new(indent, MdStyle::Plain)]
    }
}

/// A horizontal rule is three or more of the same marker, spaces allowed.
fn is_rule(line: &str) -> bool {
    let mut count = 0usize;
    let mut marker = None;
    for ch in line.chars() {
        match ch {
            '-' | '*' | '_' => {
                if marker.is_some_and(|previous| previous != ch) {
                    return false;
                }
                marker = Some(ch);
                count += 1;
            }
            ' ' | '\t' => {}
            _ => return false,
        }
    }
    count >= 3
}

/// Split a bullet ("- ") or numbered ("1. ") list marker from its content.
fn list_prefix(line: &str) -> Option<(&str, &str)> {
    let first = line.chars().next()?;
    match first {
        '-' | '*' | '+' => {
            let rest = &line[first.len_utf8()..];
            if rest.starts_with(' ') {
                Some((&line[..first.len_utf8()], rest))
            } else {
                None
            }
        }
        '0'..='9' => {
            let digits = line.chars().take_while(|ch| ch.is_ascii_digit()).count();
            let rest = &line[digits..];
            if rest.starts_with('.') || rest.starts_with(')') {
                let marker_end = digits + 1;
                let after = &line[marker_end..];
                if after.starts_with(' ') {
                    return Some((&line[..marker_end], after));
                }
            }
            None
        }
        _ => None,
    }
}

/// Split inline code and bold markup into styled spans.
///
/// Unmatched markers are kept as plain text so streaming output stays stable.
fn inline(text: &str, base: MdStyle) -> Vec<MdSpan> {
    let mut spans = Vec::new();
    let mut plain_start = 0usize;
    let mut index = 0usize;
    while let Some(ch) = text[index..].chars().next() {
        if ch == '`' {
            if let Some(offset) = text[index + 1..].find('`') {
                let end = index + 1 + offset;
                push_plain(&mut spans, &text[plain_start..index], base);
                spans.push(MdSpan::new(&text[index + 1..end], MdStyle::Code));
                index = end + 1;
                plain_start = index;
                continue;
            }
        } else if ch == '*' && text[index..].starts_with("**") {
            if let Some(offset) = text[index + 2..].find("**") {
                let end = index + 2 + offset;
                push_plain(&mut spans, &text[plain_start..index], base);
                spans.push(MdSpan::new(&text[index + 2..end], MdStyle::Bold));
                index = end + 2;
                plain_start = index;
                continue;
            }
        }
        index += ch.len_utf8();
    }
    push_plain(&mut spans, &text[plain_start..], base);
    spans
}

fn push_plain(spans: &mut Vec<MdSpan>, text: &str, style: MdStyle) {
    if !text.is_empty() {
        spans.push(MdSpan::new(text, style));
    }
}

/// Wrap styled spans to `width` display cells, carrying styles across breaks.
pub fn wrap_styled(spans: &[MdSpan], width: usize) -> Vec<StyledLine> {
    let width = width.max(1);

    // Horizontal rules expand to the full width of the view.
    if spans.len() == 1 && spans[0].style == MdStyle::Rule {
        let text = "─".repeat(width);
        let end = text.len();
        return vec![StyledLine {
            text,
            runs: vec![StyleRun {
                start: 0,
                end,
                style: MdStyle::Rule,
            }],
        }];
    }

    let mut lines = Vec::new();
    let mut current = StyledLine::default();
    let mut current_width = 0usize;

    for span in spans {
        for token in tokenize(&span.text) {
            let token_width = Span::raw(token).width();
            let is_space = token.chars().all(|ch| ch == ' ' || ch == '\t');
            if is_space {
                // Keep code indentation, but never start a prose line with spaces.
                if !current.text.is_empty() || span.style == MdStyle::CodeBlock {
                    current.push_text(token, span.style);
                    current_width += token_width;
                }
                continue;
            }
            if current_width + token_width <= width {
                current.push_text(token, span.style);
                current_width += token_width;
                continue;
            }
            if current.text.trim().is_empty() {
                current = StyledLine::default();
            } else {
                current.trim_end();
                lines.push(std::mem::take(&mut current));
            }
            current_width = 0;
            if token_width <= width {
                current.push_text(token, span.style);
                current_width = token_width;
                continue;
            }
            // A single word is wider than the line: hard-break it by characters.
            for ch in token.chars() {
                let ch_width = char_width(ch);
                if current_width + ch_width > width && !current.text.is_empty() {
                    lines.push(std::mem::take(&mut current));
                    current_width = 0;
                }
                let mut buffer = [0u8; 4];
                current.push_text(ch.encode_utf8(&mut buffer), span.style);
                current_width += ch_width;
            }
        }
    }
    let mut last = current;
    last.trim_end();
    lines.push(last);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fences_style_code_and_label_the_language() {
        let lines = parse_lines("before\n```rust\nlet x = 1;\n```\nafter");
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[1][0].style, MdStyle::Fence);
        assert!(lines[1][0].text.contains("rust"));
        assert_eq!(lines[2][0].style, MdStyle::CodeBlock);
        assert_eq!(lines[3][0].style, MdStyle::Fence);
        assert_eq!(lines[4][0].style, MdStyle::Plain);
    }

    #[test]
    fn an_unclosed_fence_keeps_streaming_as_code() {
        let lines = parse_lines("```\nfn main() {");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1][0].style, MdStyle::CodeBlock);
    }

    #[test]
    fn inline_code_and_bold_split_into_spans() {
        let spans = inline("a `b` c **d** e", MdStyle::Plain);
        assert_eq!(
            spans,
            vec![
                MdSpan::new("a ", MdStyle::Plain),
                MdSpan::new("b", MdStyle::Code),
                MdSpan::new(" c ", MdStyle::Plain),
                MdSpan::new("d", MdStyle::Bold),
                MdSpan::new(" e", MdStyle::Plain),
            ]
        );
    }

    #[test]
    fn headings_quotes_rules_and_lists_are_recognized() {
        assert_eq!(styled_line("## title")[0].style, MdStyle::Heading);
        assert_eq!(styled_line("> quoted")[0].style, MdStyle::Marker);
        assert_eq!(styled_line("---")[0].style, MdStyle::Rule);
        assert_eq!(styled_line("- item")[0], MdSpan::new("-", MdStyle::Marker));
        assert_eq!(
            styled_line("12. item")[0],
            MdSpan::new("12.", MdStyle::Marker)
        );
    }

    #[test]
    fn wrapped_lines_keep_styles_and_width() {
        let spans = vec![MdSpan::new("bold", MdStyle::Bold)];
        let lines = wrap_styled(&spans, 3);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "bol");
        assert_eq!(lines[1].text, "d");
        for line in &lines {
            assert!(Span::raw(line.text.as_str()).width() <= 3);
            assert!(line.runs.iter().all(|run| run.style == MdStyle::Bold));
        }
    }

    #[test]
    fn wide_characters_wrap_by_display_width() {
        let spans = vec![MdSpan::new("你好世界", MdStyle::Plain)];
        let lines = wrap_styled(&spans, 4);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "你好");
        assert_eq!(lines[1].text, "世界");
    }

    #[test]
    fn horizontal_rules_expand_to_the_width() {
        let spans = vec![MdSpan::new("---", MdStyle::Rule)];
        let lines = wrap_styled(&spans, 5);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "─────");
        assert_eq!(lines[0].runs.len(), 1);
    }

    #[test]
    fn empty_text_is_one_empty_line() {
        let lines = wrap_styled(&[], 10);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].text.is_empty());
    }
}
