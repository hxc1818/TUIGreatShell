//! Rendering for the GreatShell TUI.

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
    Frame,
};

use crate::{
    app::{App, BlockKind, Focus, PendingQuestion, VisibleLine},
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

    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(question_area_height),
        Constraint::Length(input_height),
        Constraint::Length(1),
    ])
    .split(area);

    draw_header(frame, chunks[0], app);
    draw_main(frame, chunks[1], app);
    draw_question(frame, chunks[2], app);
    draw_input(frame, chunks[3], app);
    draw_status(frame, chunks[4], app);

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
    Line::from(vec![
        Span::styled(gutter, style.add_modifier(Modifier::DIM)),
        Span::styled(line.text, style),
    ])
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
    let focused = app.approval.is_none() && (answering || app.focus == Focus::Input);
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
    } else if app.running {
        ("running", Style::new().fg(Color::Yellow))
    } else {
        ("idle", Style::new().fg(Color::Green))
    };
    let hints = if app.pending_question().is_some() {
        "Enter answer · Esc skip · Ctrl+J newline · Ctrl+C quit"
    } else {
        "Enter send · Ctrl+J newline · PgUp/PgDn scroll · Tab focus · Ctrl+C quit"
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
