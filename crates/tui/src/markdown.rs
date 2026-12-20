//! Lightweight markdown styling for assistant transcript text.
//!
//! This is deliberately small and dependency-free. It recognizes fenced code
//! blocks, pipe tables, headings, blockquotes, horizontal rules, bullet and
//! numbered list markers, inline code and bold spans. Incomplete markup is kept
//! as plain text, so partially streamed output always renders sensibly.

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
    /// Borders, padding and rules of a rendered table.
    Table,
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
    let raw_lines: Vec<&str> = text.split('\n').collect();
    let mut lines = Vec::new();
    let mut in_fence = false;
    let mut index = 0usize;
    while index < raw_lines.len() {
        let raw = raw_lines[index];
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
            index += 1;
            continue;
        }
        if in_fence {
            lines.push(vec![MdSpan::new(raw, MdStyle::CodeBlock)]);
            index += 1;
            continue;
        }
        if trimmed.starts_with('|') {
            if let Some((table_lines, consumed)) = parse_table(&raw_lines[index..]) {
                lines.extend(table_lines);
                index += consumed;
                continue;
            }
        }
        lines.push(styled_line(raw));
        index += 1;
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

/// Column alignment from a table separator cell (`:--`, `:-:`, `--:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Center,
    Right,
}

impl Align {
    fn from_separator(cell: &str) -> Self {
        let cell = cell.trim();
        match (cell.starts_with(':'), cell.ends_with(':')) {
            (true, true) => Align::Center,
            (false, true) => Align::Right,
            _ => Align::Left,
        }
    }
}

/// One rendered table cell: inline spans plus their display width.
struct TableCell {
    spans: Vec<MdSpan>,
    width: usize,
}

fn table_cell(text: &str, base: MdStyle) -> TableCell {
    let spans = inline(text, base);
    let width = spans
        .iter()
        .map(|span| Span::raw(span.text.as_str()).width())
        .sum();
    TableCell { spans, width }
}

/// Try to read a pipe table starting at the first line.
///
/// Returns the rendered lines and how many source lines were consumed. The
/// separator row is required, so a lone `| header |` stays plain text while a
/// partially streamed table (header and separator, no body yet) already
/// renders.
fn parse_table(lines: &[&str]) -> Option<(Vec<Vec<MdSpan>>, usize)> {
    let header_line = lines.first()?.trim_start();
    if !header_line.starts_with('|') {
        return None;
    }
    let separator_line = lines.get(1)?.trim_start();
    if !separator_line.starts_with('|') {
        return None;
    }
    let header = split_cells(header_line);
    let separator = split_cells(separator_line);
    if header.is_empty() || separator.is_empty() {
        return None;
    }
    if !separator.iter().all(|cell| is_separator_cell(cell)) {
        return None;
    }
    let aligns: Vec<Align> = separator
        .iter()
        .map(|cell| Align::from_separator(cell))
        .collect();

    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut consumed = 2usize;
    for line in &lines[2..] {
        let trimmed = line.trim_start();
        if !trimmed.starts_with('|') {
            break;
        }
        rows.push(split_cells(trimmed));
        consumed += 1;
    }
    Some((render_table(&header, &aligns, &rows), consumed))
}

/// Split one pipe row into trimmed cells, honoring `\|` escapes.
fn split_cells(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let body = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let body = if body.ends_with('|') && !body.ends_with("\\|") {
        &body[..body.len() - 1]
    } else {
        body
    };
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = body.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if chars.peek() == Some(&'|') => {
                chars.next();
                current.push('|');
            }
            '|' => {
                cells.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    cells.push(current.trim().to_string());
    cells
}

fn is_separator_cell(cell: &str) -> bool {
    let cell = cell.trim();
    let inner = cell.strip_prefix(':').unwrap_or(cell);
    let inner = inner.strip_suffix(':').unwrap_or(inner);
    !inner.is_empty() && inner.chars().all(|ch| ch == '-')
}

fn render_table(header: &[String], aligns: &[Align], rows: &[Vec<String>]) -> Vec<Vec<MdSpan>> {
    let columns = header
        .len()
        .max(aligns.len())
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if columns == 0 {
        return Vec::new();
    }
    let header_cells: Vec<TableCell> = header
        .iter()
        .map(|cell| table_cell(cell, MdStyle::Bold))
        .collect();
    let body_cells: Vec<Vec<TableCell>> = rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| table_cell(cell, MdStyle::Plain))
                .collect()
        })
        .collect();

    let mut widths = vec![0usize; columns];
    for (index, cell) in header_cells.iter().enumerate() {
        widths[index] = widths[index].max(cell.width);
    }
    for row in &body_cells {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(cell.width);
        }
    }

    let mut out = Vec::with_capacity(body_cells.len() + 2);
    out.push(render_table_row(&header_cells, &widths, aligns));
    out.push(vec![MdSpan::new(table_rule(&widths), MdStyle::Table)]);
    for row in &body_cells {
        out.push(render_table_row(row, &widths, aligns));
    }
    out
}

fn render_table_row(cells: &[TableCell], widths: &[usize], aligns: &[Align]) -> Vec<MdSpan> {
    let mut spans = Vec::new();
    spans.push(MdSpan::new("│", MdStyle::Table));
    for (index, &width) in widths.iter().enumerate() {
        let cell = cells.get(index);
        let cell_width = cell.map(|cell| cell.width).unwrap_or(0);
        let pad = width.saturating_sub(cell_width);
        let (left, right) = match aligns.get(index).copied().unwrap_or(Align::Left) {
            Align::Left => (0, pad),
            Align::Center => (pad / 2, pad - pad / 2),
            Align::Right => (pad, 0),
        };
        spans.push(MdSpan::new(" ", MdStyle::Table));
        if left > 0 {
            spans.push(MdSpan::new(" ".repeat(left), MdStyle::Table));
        }
        if let Some(cell) = cell {
            spans.extend(cell.spans.iter().cloned());
        }
        if right > 0 {
            spans.push(MdSpan::new(" ".repeat(right), MdStyle::Table));
        }
        spans.push(MdSpan::new(" ", MdStyle::Table));
        spans.push(MdSpan::new("│", MdStyle::Table));
    }
    spans
}

fn table_rule(widths: &[usize]) -> String {
    let mut text = String::from("├");
    for (index, width) in widths.iter().enumerate() {
        if index > 0 {
            text.push('┼');
        }
        text.push_str(&"─".repeat(width + 2));
    }
    text.push('┤');
    text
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

    // Table rows are already laid out: never wrap them, just clip to width.
    if spans.iter().any(|span| span.style == MdStyle::Table) {
        return vec![clip_line(spans, width)];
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

/// One unwrapped line clipped to `width` display cells on char boundaries.
fn clip_line(spans: &[MdSpan], width: usize) -> StyledLine {
    let mut line = StyledLine::default();
    let mut used = 0usize;
    'outer: for span in spans {
        for ch in span.text.chars() {
            let ch_width = char_width(ch);
            if used + ch_width > width {
                break 'outer;
            }
            let mut buffer = [0u8; 4];
            line.push_text(ch.encode_utf8(&mut buffer), span.style);
            used += ch_width;
        }
    }
    line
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

    fn line_text(spans: &[MdSpan]) -> String {
        spans.iter().map(|span| span.text.as_str()).collect()
    }

    #[test]
    fn tables_align_cells_and_style_the_header() {
        let lines = parse_lines("| Name | Age |\n| --- | --- |\n| Ann | 30 |");
        assert_eq!(lines.len(), 3);
        assert_eq!(line_text(&lines[0]), "│ Name │ Age │");
        assert_eq!(line_text(&lines[1]), "├──────┼─────┤");
        assert_eq!(line_text(&lines[2]), "│ Ann  │ 30  │");
        assert!(lines[0].iter().any(|span| span.style == MdStyle::Bold));
        assert!(lines[1].iter().all(|span| span.style == MdStyle::Table));
    }

    #[test]
    fn tables_respect_alignment_markers() {
        let lines = parse_lines("| left | mid | right |\n| :--- | :---: | ---: |\n| x | y | z |");
        assert_eq!(line_text(&lines[2]), "│ x    │  y  │     z │");
    }

    #[test]
    fn ragged_rows_are_padded_with_empty_cells() {
        let lines = parse_lines("| a | b | c |\n|---|---|---|\n| 1 |");
        assert_eq!(line_text(&lines[2]), "│ 1 │   │   │");
    }

    #[test]
    fn cjk_cells_count_display_width() {
        let lines = parse_lines("| 名 | 值 |\n| --- | --- |\n| 你好 | 1 |");
        assert_eq!(line_text(&lines[0]), "│ 名   │ 值 │");
        assert_eq!(line_text(&lines[2]), "│ 你好 │ 1  │");
        let widths: Vec<usize> = lines
            .iter()
            .map(|line| Span::raw(line_text(line)).width())
            .collect();
        assert!(widths.windows(2).all(|pair| pair[0] == pair[1]));
    }

    #[test]
    fn pipe_lines_without_a_separator_stay_plain_text() {
        let lines = parse_lines("| a | b |\n| c | d |");
        assert_eq!(lines.len(), 2);
        assert!(lines
            .iter()
            .flatten()
            .all(|span| span.style == MdStyle::Plain));
        assert_eq!(line_text(&lines[0]), "| a | b |");
    }

    #[test]
    fn a_streaming_table_renders_the_header_before_body_rows() {
        let lines = parse_lines("| a | b |\n| --- | --- |");
        assert_eq!(lines.len(), 2);
        assert_eq!(line_text(&lines[0]), "│ a │ b │");
        assert_eq!(line_text(&lines[1]), "├───┼───┤");
    }

    #[test]
    fn table_lines_are_clipped_not_wrapped() {
        let lines = parse_lines("| abc | def |\n|---|---|\n| 123 | 456 |");
        let wrapped = wrap_styled(&lines[0], 6);
        assert_eq!(wrapped.len(), 1);
        assert!(Span::raw(wrapped[0].text.as_str()).width() <= 6);
        assert!(wrapped[0]
            .runs
            .iter()
            .all(|run| run.end <= wrapped[0].text.len()));
    }
}
