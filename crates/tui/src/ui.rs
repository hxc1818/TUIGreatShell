//! Rendering for the GreatShell TUI.

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
    Frame,
};

use crate::{
    app::{slash_matches, App, BlockKind, Focus, PendingQuestion, VisibleLine},
    markdown::MdStyle,
    wrap::wrap,
};

/// Cells reserved on the left of every transcript line for the role marker.
const GUTTER: usize = 7;

/// Draw one frame.
pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let input_width = area.width.saturating_sub(2).max(1) as usize;
    let input_lines = wrap(&app.input.text(), input_width).len().clamp(1, 8);
    let input_height = input_lines as u16 + 2;
    let question_area_height = question_height(app, area);
    let matches = if app.modal_active() {
        Vec::new()
    } else {
        slash_matches(&app.input.text())
    };
    let hint_height = if matches.is_empty() { 0 } else { 1 };

    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(question_area_height),
        Constraint::Length(hint_height),
        Constraint::Length(input_height),
        Constraint::Length(1),
    ])
    .split(area);

    draw_header(frame, chunks[0], app);
    draw_main(frame, chunks[1], app);
    draw_question(frame, chunks[2], app);
    draw_slash_hint(frame, chunks[3], &matches);
    draw_input(frame, chunks[4], app);
    draw_status(frame, chunks[5], app);

    if app.picker.is_some() {
        draw_model_picker(frame, area, app);
    }
    if app.approval.is_some() {
        draw_approval(frame, area, app);
    }
}

fn draw_header(frame: &mut Frame, area: Rect, app: &App) {
    let line = Line::from(vec![
        Span::styled(
            " GreatShell",
            Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            format!("{} / {}", app.provider, app.model),
            Style::new().fg(Color::Yellow),
        ),
        Span::raw("  "),
        Span::styled(
            format!("session {}", app.session_label),
            Style::new().fg(Color::DarkGray),
        ),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}

fn draw_main(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.width >= 72 {
        let side_width = (area.width / 3).clamp(24, 40);
        let chunks =
            Layout::horizontal([Constraint::Min(20), Constraint::Length(side_width)]).split(area);
        draw_transcript(frame, chunks[0], app);
        draw_side_panel(frame, chunks[1], app);
    } else {
        draw_transcript(frame, area, app);
    }
}

fn draw_transcript(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let wrap_width = area.width.saturating_sub(GUTTER as u16).max(1);
    app.transcript.ensure_wrapped(wrap_width);
    if app.transcript.total_lines() == 0 {
        let hint = Paragraph::new(Line::from(Span::styled(
            "Type a message below and press Enter.",
            Style::new().fg(Color::DarkGray),
        )));
        frame.render_widget(hint, area);
        return;
    }
    let range = app.transcript.visible_range(area.height as usize);
    let visible = app.transcript.visible(range.start, range.end);
    let lines: Vec<Line<'_>> = visible.into_iter().map(render_line).collect();
    frame.render_widget(Paragraph::new(Text::from(lines)), area);
}

fn render_line(line: VisibleLine<'_>) -> Line<'_> {
    if line.kind == BlockKind::Separator {
        return Line::from("");
    }
    let (marker, style) = block_style(line.kind);
    let gutter = if line.first {
        let mut gutter = String::from(marker);
        while gutter.len() < GUTTER {
            gutter.push(' ');
        }
        gutter
    } else {
        " ".repeat(GUTTER)
    };
    let mut spans = vec![Span::styled(gutter, style.add_modifier(Modifier::DIM))];
    if line.runs.is_empty() {
        spans.push(Span::styled(line.text, style));
    } else {
        for run in line.runs {
            let text = line.text.get(run.start..run.end).unwrap_or("");
            spans.push(Span::styled(text, md_style(style, run.style)));
        }
    }
    Line::from(spans)
}

/// Combine the block style with a markdown run style.
fn md_style(base: Style, markdown: MdStyle) -> Style {
    match markdown {
        MdStyle::Plain => base,
        MdStyle::Bold => base.add_modifier(Modifier::BOLD),
        MdStyle::Code => base.fg(Color::Yellow),
        MdStyle::Heading => base.fg(Color::Cyan).add_modifier(Modifier::BOLD),
        MdStyle::Quote => base.fg(Color::DarkGray).add_modifier(Modifier::ITALIC),
        MdStyle::Rule => base.fg(Color::DarkGray),
        MdStyle::Marker => base.fg(Color::Cyan),
        MdStyle::Fence => base.fg(Color::DarkGray).add_modifier(Modifier::ITALIC),
        MdStyle::CodeBlock => base.fg(Color::Green),
        MdStyle::Table => base.fg(Color::Gray),
    }
}

fn block_style(kind: BlockKind) -> (&'static str, Style) {
    match kind {
        BlockKind::User => (
            "you>",
            Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        ),
        BlockKind::Assistant => ("agent>", Style::new()),
        BlockKind::Reasoning => (
            "think>",
            Style::new()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC),
        ),
        BlockKind::ToolCall => ("tool>", Style::new().fg(Color::Yellow)),
        BlockKind::ToolResult => ("ok>", Style::new().fg(Color::Gray)),
        BlockKind::ToolError => ("err>", Style::new().fg(Color::Red)),
        BlockKind::Nudge => ("nudge>", Style::new().fg(Color::Magenta)),
        BlockKind::Compaction => ("note>", Style::new().fg(Color::Blue)),
        BlockKind::Finished => (
            "done>",
            Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
        ),
        BlockKind::Aborted => (
            "stop>",
            Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
        BlockKind::Error => (
            "error>",
            Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
        BlockKind::Separator => ("", Style::new()),
    }
}

/// Height reserved for the pending question, if any.
fn question_height(app: &App, area: Rect) -> u16 {
    let Some(question) = app.pending_question() else {
        return 0;
    };
    let inner = area.width.saturating_sub(2).max(1) as usize;
    let lines = wrap(&question_text(question), inner).len() as u16;
    let max = (area.height / 2).max(3);
    lines.saturating_add(2).clamp(3, max)
}

/// The question plus its numbered options, one per line.
fn question_text(question: &PendingQuestion) -> String {
    render_question(&question.question, &question.options)
}

fn render_question(question: &str, options: &[String]) -> String {
    let mut text = question.to_string();
    for (index, option) in options.iter().enumerate() {
        text.push('\n');
        text.push_str(&format!("{}. {option}", index + 1));
    }
    text
}

fn draw_question(frame: &mut Frame, area: Rect, app: &App) {
    let Some(question) = app.pending_question() else {
        return;
    };
    if area.width < 4 || area.height < 3 {
        return;
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::new().fg(Color::Yellow))
        .title(" question ");
    let paragraph = Paragraph::new(question_text(question))
        .block(block)
        .wrap(Wrap { trim: false })
        .style(Style::new().fg(Color::Yellow));
    frame.render_widget(paragraph, area);
}

/// One-line hint listing the slash commands matching the input prefix.
fn draw_slash_hint(frame: &mut Frame, area: Rect, matches: &[&str]) {
    if area.height == 0 || matches.is_empty() {
        return;
    }
    let mut spans = vec![Span::raw(" ")];
    for (index, command) in matches.iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled(" · ", Style::new().fg(Color::DarkGray)));
        }
        spans.push(Span::styled(*command, Style::new().fg(Color::Cyan)));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_side_panel(frame: &mut Frame, area: Rect, app: &App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::new().fg(Color::DarkGray))
        .title(" agent ");
    let state = if app.approval.is_some() {
        "approval"
    } else if app.pending_question().is_some() {
        "question"
    } else if app.running {
        "running"
    } else {
        "idle"
    };
    let mut lines: Vec<Line<'_>> = Vec::new();
    lines.push(Line::from(vec![
        Span::styled("main", Style::new().add_modifier(Modifier::BOLD)),
        Span::raw(" · "),
        Span::styled(state, state_style(state)),
    ]));
    lines.push(Line::from(Span::styled(
        format!("{} / {}", app.provider, app.model),
        Style::new().fg(Color::DarkGray),
    )));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "todos",
        Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
    )));
    if app.todos.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (none yet)",
            Style::new().fg(Color::DarkGray),
        )));
    } else {
        for todo in &app.todos {
            lines.push(Line::from(Span::raw(format!("  {todo}"))));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "tasks",
        Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
    )));
    if app.task_hints.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (none yet)",
            Style::new().fg(Color::DarkGray),
        )));
    } else {
        for hint in &app.task_hints {
            lines.push(Line::from(Span::raw(format!("  {hint}"))));
        }
    }
    let paragraph = Paragraph::new(lines)
        .block(block)
        .wrap(Wrap { trim: false });
    frame.render_widget(paragraph, area);
}

fn state_style(state: &str) -> Style {
    match state {
        "running" => Style::new().fg(Color::Yellow),
        "question" => Style::new().fg(Color::Yellow),
        "approval" => Style::new().fg(Color::Red),
        _ => Style::new().fg(Color::Green),
    }
}

fn draw_input(frame: &mut Frame, area: Rect, app: &App) {
    let answering = app.pending_question().is_some();
    let focused =
        app.approval.is_none() && app.picker.is_none() && (answering || app.focus == Focus::Input);
    let border_style = if answering {
        Style::new().fg(Color::Yellow)
    } else if app.running {
        Style::new().fg(Color::DarkGray)
    } else if focused {
        Style::new().fg(Color::Cyan)
    } else {
        Style::new().fg(Color::DarkGray)
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style)
        .title(if answering { " answer " } else { " message " });
    let text_style = if app.running && !answering {
        Style::new().fg(Color::DarkGray)
    } else {
        Style::new()
    };
    let inner_width = area.width.saturating_sub(2).max(1) as usize;
    let lines: Vec<Line<'_>> = wrap(&app.input.text(), inner_width)
        .into_iter()
        .map(|line| Line::from(Span::styled(line, text_style)))
        .collect();
    frame.render_widget(Paragraph::new(Text::from(lines)).block(block), area);

    if focused && area.width > 2 && area.height > 2 {
        let wrapped = wrap(&app.input.prefix(), inner_width);
        let row = wrapped.len().saturating_sub(1);
        let column = wrapped
            .last()
            .map(|line| Span::raw(line.as_str()).width())
            .unwrap_or(0);
        let max_row = area.height as usize - 3;
        let x = area.x + 1 + column.min(inner_width.saturating_sub(1)) as u16;
        let y = area.y + 1 + row.min(max_row) as u16;
        frame.set_cursor_position((x, y));
    }
}

fn draw_status(frame: &mut Frame, area: Rect, app: &App) {
    let (label, style) = if app.approval.is_some() {
        (
            "approval",
            Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        )
    } else if app.pending_question().is_some() {
        (
            "question",
            Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        )
    } else if app.picker.is_some() {
        (
            "model",
            Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        )
    } else if app.running {
        ("running", Style::new().fg(Color::Yellow))
    } else {
        ("idle", Style::new().fg(Color::Green))
    };
    let hints = if app.picker.is_some() {
        "Type filter · Up/Down select · Enter switch · Esc close"
    } else if app.pending_question().is_some() {
        "Enter answer · Esc skip · Ctrl+J newline · Ctrl+C quit"
    } else {
        "Enter send · Ctrl+O models · Ctrl+J newline · PgUp/PgDn scroll · Tab focus · Ctrl+C quit"
    };
    let line = Line::from(vec![
        Span::styled(format!(" {label} "), style),
        Span::styled(format!("· {}", app.status), Style::new().fg(Color::Gray)),
        Span::raw("  "),
        Span::styled(hints, Style::new().fg(Color::DarkGray)),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}

fn draw_approval(frame: &mut Frame, area: Rect, app: &App) {
    let Some(approval) = &app.approval else {
        return;
    };
    let popup = centered(area, 80, 60);
    if popup.width < 8 || popup.height < 4 {
        return;
    }
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::new().fg(Color::Yellow))
        .title(" approval needed ");
    let mut lines: Vec<Line<'_>> = Vec::new();
    lines.push(Line::from(vec![
        Span::styled("tool  ", Style::new().fg(Color::DarkGray)),
        Span::styled(
            approval.tool.clone(),
            Style::new().add_modifier(Modifier::BOLD),
        ),
    ]));
    lines.push(Line::from(""));
    const MAX_ARGUMENT_LINES: usize = 40;
    for line in approval.arguments.lines().take(MAX_ARGUMENT_LINES) {
        lines.push(Line::from(Span::raw(line)));
    }
    if approval.arguments.lines().count() > MAX_ARGUMENT_LINES {
        lines.push(Line::from(Span::styled(
            "... (arguments truncated)",
            Style::new().fg(Color::DarkGray),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(
            "[y]",
            Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" allow once   "),
        Span::styled(
            "[a]",
            Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" always   "),
        Span::styled(
            "[n]",
            Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" deny"),
    ]));
    let paragraph = Paragraph::new(lines)
        .block(block)
        .wrap(Wrap { trim: false });
    frame.render_widget(paragraph, popup);
}

/// Centered overlay for switching models, with a filter line and scrolling list.
fn draw_model_picker(frame: &mut Frame, area: Rect, app: &mut App) {
    let popup = centered(area, 70, 70);
    if popup.width < 12 || popup.height < 5 {
        return;
    }
    let filtered = app.filtered_models();
    let total = app.models.len();
    let current = app.model.clone();
    let Some(picker) = app.picker.as_mut() else {
        return;
    };

    frame.render_widget(Clear, popup);
    let title = format!(" select model · {}/{} ", filtered.len(), total);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::new().fg(Color::Cyan))
        .title(title);
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .split(inner);

    let filter = Line::from(vec![
        Span::styled("filter: ", Style::new().fg(Color::DarkGray)),
        Span::styled(picker.filter.as_str(), Style::new().fg(Color::White)),
    ]);
    frame.render_widget(Paragraph::new(filter), chunks[0]);
    let filter_width = Span::raw(picker.filter.as_str()).width();
    let inner_width = chunks[0].width as usize;
    let column = (8 + filter_width).min(inner_width.saturating_sub(1));
    let cursor_x = chunks[0].x.saturating_add(column as u16);
    let cursor_y = chunks[0].y;
    frame.set_cursor_position((cursor_x, cursor_y));

    let list_area = chunks[1];
    let range = picker.window(filtered.len(), list_area.height as usize);
    if filtered.is_empty() {
        let hint = Span::styled("  no matching models", Style::new().fg(Color::DarkGray));
        frame.render_widget(Paragraph::new(Line::from(hint)), list_area);
    } else {
        let selected = picker.selected;
        let width = list_area.width as usize;
        let lines: Vec<Line<'static>> = range
            .map(|index| {
                let name = filtered.get(index).map(String::as_str).unwrap_or("");
                model_row(name, index == selected, name == current.as_str(), width)
            })
            .collect();
        frame.render_widget(Paragraph::new(Text::from(lines)), list_area);
    }

    let footer = Line::from(vec![
        Span::styled("Up/Down", Style::new().fg(Color::Cyan)),
        Span::styled(" select · ", Style::new().fg(Color::DarkGray)),
        Span::styled("Enter", Style::new().fg(Color::Cyan)),
        Span::styled(" switch · ", Style::new().fg(Color::DarkGray)),
        Span::styled("Esc", Style::new().fg(Color::Cyan)),
        Span::styled(" close", Style::new().fg(Color::DarkGray)),
    ]);
    frame.render_widget(Paragraph::new(footer), chunks[2]);
}

/// One row of the model list: selection marker, name and current marker.
fn model_row(name: &str, selected: bool, current: bool, width: usize) -> Line<'static> {
    let suffix = if current { "  (current)" } else { "" };
    let available = width.saturating_sub(2).saturating_sub(suffix.len());
    let marker_style = if selected {
        Style::new().fg(Color::Cyan)
    } else {
        Style::new().fg(Color::DarkGray)
    };
    let name_style = if selected {
        Style::new().fg(Color::White).add_modifier(Modifier::BOLD)
    } else {
        Style::new()
    };
    let mut spans = vec![
        Span::styled(if selected { "› " } else { "  " }, marker_style),
        Span::styled(truncate_width(name, available), name_style),
    ];
    if current {
        spans.push(Span::styled(suffix, Style::new().fg(Color::Green)));
    }
    Line::from(spans)
}

/// Truncate `text` to at most `width` display cells.
fn truncate_width(text: &str, width: usize) -> String {
    if Span::raw(text).width() <= width {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let mut buffer = [0u8; 4];
        let piece: &str = ch.encode_utf8(&mut buffer);
        let ch_width = Span::raw(piece).width();
        if used + ch_width > width {
            break;
        }
        used += ch_width;
        out.push(ch);
    }
    out
}

fn centered(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let vertical = Layout::vertical([
        Constraint::Percentage((100 - percent_y) / 2),
        Constraint::Percentage(percent_y),
        Constraint::Percentage((100 - percent_y) / 2),
    ])
    .split(area);
    let horizontal = Layout::horizontal([
        Constraint::Percentage((100 - percent_x) / 2),
        Constraint::Percentage(percent_x),
        Constraint::Percentage((100 - percent_x) / 2),
    ])
    .split(vertical[1]);
    horizontal[1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_the_question_with_numbered_options() {
        let options = vec!["sqlite".to_string(), "postgres".to_string()];
        assert_eq!(
            render_question("Which database?", &options),
            "Which database?\n1. sqlite\n2. postgres"
        );
    }

    #[test]
    fn renders_a_bare_question_without_options() {
        assert_eq!(render_question("Continue?", &[]), "Continue?");
    }
}
