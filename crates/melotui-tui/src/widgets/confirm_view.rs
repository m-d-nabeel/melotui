use crate::keybinding::{KeyAction, KeyContext, KeyRegistry};
use crate::widgets::help_view::key_for;
use crate::widgets::notification_popup::wrapped_lines;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
};

use melotui_core::AppState;

pub fn draw(frame: &mut Frame, area: Rect, state: &AppState, registry: &KeyRegistry) {
    let Some(dialog) = state.confirm_dialog() else {
        return;
    };

    let t = crate::theme::get_theme(state);

    // The keys as they are bound, not as they once were.
    let key =
        |action| key_for(registry, KeyContext::Confirm, action).unwrap_or_else(|| "—".to_string());
    let (yes, no) = (key(KeyAction::ConfirmYes), key(KeyAction::ConfirmNo));
    let question = Span::styled(
        &dialog.message,
        Style::default()
            .fg(t.accent_warning)
            .add_modifier(Modifier::BOLD),
    );
    let answers = [
        Span::styled(format!("[{yes}]"), Style::default().fg(t.accent_playing)),
        Span::raw(" yes / "),
        Span::styled(format!("[{no}]"), Style::default().fg(t.accent_error)),
        Span::raw(" no"),
    ];

    // A centred box as wide as what it says, with a space and a border on
    // each side. What is too long for the screen on one line has the answers
    // on their own, below the question, for them always to be seen.
    let widest = usize::from(area.width.saturating_sub(4));
    let answers_width: usize = answers.iter().map(Span::width).sum();
    let width = question.width() + 2 + answers_width + 4;
    let (popup_width, question_lines) = if width <= widest {
        (width, 0)
    } else {
        let lines = wrapped_lines(&dialog.message, widest.saturating_sub(2));
        (widest, lines as u16)
    };

    let popup_area = centered_rect(popup_width as u16, question_lines + 3, area);

    crate::widgets::clear_for_popup(frame, popup_area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(t.accent_warning))
        .style(Style::default().bg(t.bg_overlay).fg(t.text()));

    let inner = block.inner(popup_area);
    frame.render_widget(block, popup_area);

    let [above, last] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(inner);
    let mut line = Line::from(answers.to_vec());
    if question_lines == 0 {
        line.spans.splice(0..0, [question, Span::raw("  ")]);
    } else {
        let question = Paragraph::new(Line::from(question)).wrap(Wrap { trim: true });
        frame.render_widget(question.alignment(Alignment::Center), above);
    }
    frame.render_widget(Paragraph::new(line).alignment(Alignment::Center), last);
}

fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Fill(1),
            Constraint::Length(height),
            Constraint::Fill(1),
        ])
        .split(area);

    let horiz = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Fill(1),
            Constraint::Length(width),
            Constraint::Fill(1),
        ])
        .split(vert[1]);

    horiz[1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use melotui_core::{AppMsg, library::Library, message::ui::UIMsg, reducer};

    /// What the dialog says of a playlist on a screen this wide, without its
    /// spaces: a wide character's second cell is one.
    fn shown(name: &str, width: u16) -> String {
        let mut state = AppState::new(
            Library::new(vec![], vec![], std::collections::HashMap::new()),
            &melotui_core::config::AppConfig::default(),
        );
        reducer::reduce(
            &mut state,
            AppMsg::UI(UIMsg::ShowConfirm {
                message: format!("Delete playlist \"{name}\"?"),
                on_confirm: Box::new(AppMsg::RequestQuit),
            }),
        );
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 12)).unwrap();
        terminal
            .draw(|frame| draw(frame, frame.area(), &state, &KeyRegistry::default()))
            .unwrap();
        let cells = terminal.backend().buffer().content();
        cells
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .filter(|cell| !" │─╭╮╰╯".contains(cell))
            .collect()
    }

    #[test]
    fn the_whole_question_and_both_answers_are_shown() {
        let long = "Songs for a long drive home through the rain at night, volume two";
        for name in [
            "Mix",
            "A considerably longer playlist name",
            "夜に駆ける",
            long,
        ] {
            for width in [40, 60, 80, 100, 160] {
                let asked = format!("Deleteplaylist\"{name}\"?[y]yes/[n]no").replace(' ', "");
                assert_eq!(shown(name, width), asked, "{width} wide");
            }
        }
        // One longer than the whole screen leaves the answers to be seen.
        let shown = shown(&"word ".repeat(200), 40);
        assert!(shown.ends_with("[y]yes/[n]no"), "{shown}");
    }
}
