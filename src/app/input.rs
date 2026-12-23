//! Normalize navigation events once, before dispatch to any screen or overlay.
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};

use unicode_segmentation::UnicodeSegmentation;

pub(super) const NAVIGATION_BATCH_STEPS: usize = 4;
pub(super) const NAVIGATION_SCAN_LIMIT: usize = 128;

/// Only unmodified keyboard steps can belong to a buffered run of navigation.
pub(super) fn scroll_direction(event: &Event) -> Option<KeyCode> {
    let Event::Key(key) = event else { return None };
    if key.kind != KeyEventKind::Press || key.modifiers != KeyModifiers::NONE {
        return None;
    }
    match key.code {
        KeyCode::Up | KeyCode::Char('k') => Some(KeyCode::Up),
        KeyCode::Down | KeyCode::Char('j') => Some(KeyCode::Down),
        _ => None,
    }
}

pub(super) fn quit_pressed(event: &Event) -> bool {
    matches!(event, Event::Key(key) if key.code == KeyCode::Char('q') && key.kind == KeyEventKind::Press)
}

pub(super) fn navigation_key(event: Event) -> Option<KeyEvent> {
    match event {
        Event::Key(key) if key.kind == KeyEventKind::Press => Some(key),
        Event::Mouse(mouse) => match mouse.kind {
            MouseEventKind::ScrollUp => Some(KeyEvent::new(KeyCode::Up, mouse.modifiers)),
            MouseEventKind::ScrollDown => Some(KeyEvent::new(KeyCode::Down, mouse.modifiers)),
            _ => None,
        },
        _ => None,
    }
}

/// Release all button reporting so the terminal owns selection and PRIMARY paste.
pub(super) fn set_mouse_capture(
    writer: &mut impl std::io::Write,
    enabled: bool,
) -> std::io::Result<()> {
    if enabled {
        crossterm::execute!(writer, crossterm::event::EnableMouseCapture)
    } else {
        crossterm::execute!(writer, crossterm::event::DisableMouseCapture)
    }
}

pub(super) fn paste_text(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_control())
        .take(4096)
        .collect()
}

pub(super) fn paste_height(input: &mut String, text: &str) {
    let text = text.trim();
    if text.chars().all(|ch| ch.is_ascii_digit()) {
        input.extend(text.chars().take(12usize.saturating_sub(input.len())));
    }
}

pub(super) fn edit_text(text: &mut String, cursor: &mut usize, key: KeyCode) {
    let previous = text[..*cursor]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(index, _)| index);
    let next = *cursor + text[*cursor..].graphemes(true).next().map_or(0, str::len);
    match key {
        KeyCode::Left => *cursor = previous,
        KeyCode::Right => *cursor = next,
        KeyCode::Home => *cursor = 0,
        KeyCode::End => *cursor = text.len(),
        KeyCode::Backspace => {
            text.drain(previous..*cursor);
            *cursor = previous;
        }
        KeyCode::Delete => {
            text.drain(*cursor..next);
        }
        _ => {}
    }
}

pub(super) fn visible_edit_text(value: &str, cursor: usize, width: usize) -> (&str, &str) {
    use ratatui::text::Span;
    let (before, after) = value.split_at(cursor);
    let before_width = Span::raw(before).width();
    let after_width = Span::raw(after).width();
    if before_width + after_width <= width {
        return (before, after);
    }

    fn fit_chars<'a>(chars: impl Iterator<Item = &'a str>, room: &mut usize) -> usize {
        let mut bytes = 0;
        for ch in chars {
            let columns = Span::raw(ch).width();
            let Some(left) = room.checked_sub(columns) else {
                break;
            };
            *room = left;
            bytes += ch.len();
        }
        bytes
    }

    let cursor_width = after
        .graphemes(true)
        .next()
        .map_or(0, |g| Span::raw(g).width());
    let after_room = after_width.min((width / 2).max(cursor_width)).min(width);
    let mut before_room = width - after_room;
    let prefix_bytes = fit_chars(before.graphemes(true).rev(), &mut before_room);
    let mut remaining = before_room + after_room;
    let suffix_bytes = fit_chars(after.graphemes(true), &mut remaining);
    (
        &before[before.len() - prefix_bytes..],
        &after[..suffix_bytes],
    )
}

/// Highlight the grapheme at the insertion point. Only an end cursor needs
/// its own cell, so moving within the text never inserts a visible gap.
pub(super) fn search_cursor(value: &str, cursor: usize, width: usize) -> (&str, &str, &str) {
    let room = width.saturating_sub(usize::from(cursor == value.len()));
    let (before, after) = visible_edit_text(value, cursor, room);
    match after.graphemes(true).next() {
        Some(current) => (before, current, &after[current.len()..]),
        None => (before, " ", ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    #[test]
    fn search_cursor_keeps_whole_graphemes_visible_during_edits() {
        let mut query = String::from("12e\u{301}🐇45");
        let mut cursor = 2;
        assert_eq!(search_cursor(&query, cursor, 7), ("12", "e\u{301}", "🐇45"));
        edit_text(&mut query, &mut cursor, KeyCode::Right);
        assert_eq!(search_cursor(&query, cursor, 2), ("", "🐇", ""));
        edit_text(&mut query, &mut cursor, KeyCode::Backspace);
        assert_eq!(query, "12🐇45");
        edit_text(&mut query, &mut cursor, KeyCode::Delete);
        assert_eq!(query, "1245");
        edit_text(&mut query, &mut cursor, KeyCode::End);
        assert_eq!(search_cursor(&query, cursor, 3), ("45", " ", ""));
        edit_text(&mut query, &mut cursor, KeyCode::Home);
        assert_eq!(search_cursor(&query, cursor, 3), ("", "1", "24"));
    }

    #[test]
    fn selection_mode_releases_button_motion_and_sgr_mouse_reporting() {
        let mut bytes = Vec::new();
        set_mouse_capture(&mut bytes, false).unwrap();
        for sequence in [
            b"\x1b[?1000l",
            b"\x1b[?1002l",
            b"\x1b[?1003l",
            b"\x1b[?1006l",
        ] {
            assert!(bytes.windows(sequence.len()).any(|part| part == sequence));
        }
        assert!(!bytes.contains(&b'h'));
    }

    #[test]
    fn paste_strips_control_characters_and_preserves_unicode() {
        assert_eq!(paste_text("VRSC@\r\n\t\x1b\0🌱"), "VRSC@🌱");
        let mut height = "12".to_string();
        paste_height(&mut height, "34");
        assert_eq!(height, "1234");
        paste_height(&mut height, "foo56");
        assert_eq!(height, "1234");
    }

    fn mouse(kind: MouseEventKind) -> Event {
        Event::Mouse(MouseEvent {
            kind,
            column: 12,
            row: 8,
            modifiers: KeyModifiers::NONE,
        })
    }
    #[test]
    fn each_reported_wheel_event_becomes_exactly_one_arrow_step() {
        for (kind, code) in [
            (MouseEventKind::ScrollUp, KeyCode::Up),
            (MouseEventKind::ScrollDown, KeyCode::Down),
        ] {
            let key = navigation_key(mouse(kind)).expect("wheel must reach shared navigation");
            assert_eq!(key.code, code);
            assert_eq!(key.kind, KeyEventKind::Press);
            assert_eq!(
                (0..3).filter_map(|_| navigation_key(mouse(kind))).count(),
                3
            );
        }
    }
    #[test]
    fn pointer_motion_buttons_and_key_release_never_trigger_navigation() {
        for kind in [
            MouseEventKind::Moved,
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::ScrollLeft,
            MouseEventKind::ScrollRight,
        ] {
            assert!(navigation_key(mouse(kind)).is_none());
        }
        let mut key = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(navigation_key(Event::Key(key)), Some(key));
        key.kind = KeyEventKind::Release;
        assert!(navigation_key(Event::Key(key)).is_none());
    }
}
