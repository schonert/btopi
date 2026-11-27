//! Turns egui events into the bytes a terminal application expects.

use egui::{Event, Key, Modifiers};
use vt100::{MouseProtocolEncoding, MouseProtocolMode};

fn seq(s: &str) -> Option<Vec<u8>> {
    Some(s.as_bytes().to_vec())
}

fn arrow(c: char, application_cursor: bool) -> Option<Vec<u8>> {
    Some(if application_cursor {
        format!("\x1bO{c}").into_bytes()
    } else {
        format!("\x1b[{c}").into_bytes()
    })
}

/// Special keys only. Printable characters arrive separately as `Event::Text`,
/// so mapping them here too would send everything twice.
fn key_bytes(key: Key, mods: &Modifiers, application_cursor: bool) -> Option<Vec<u8>> {
    if mods.ctrl && !mods.alt && !mods.mac_cmd {
        // Ctrl+A..Ctrl+Z collapse to control bytes 1..26.
        let name = format!("{key:?}");
        let mut chars = name.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() {
                return Some(vec![c as u8 - b'a' + 1]);
            }
        }
    }
    match key {
        Key::ArrowUp => arrow('A', application_cursor),
        Key::ArrowDown => arrow('B', application_cursor),
        Key::ArrowRight => arrow('C', application_cursor),
        Key::ArrowLeft => arrow('D', application_cursor),
        Key::Enter => seq("\r"),
        Key::Escape => seq("\x1b"),
        Key::Tab => seq("\t"),
        Key::Backspace => seq("\x7f"),
        Key::Delete => seq("\x1b[3~"),
        Key::Insert => seq("\x1b[2~"),
        Key::Home => seq("\x1b[H"),
        Key::End => seq("\x1b[F"),
        Key::PageUp => seq("\x1b[5~"),
        Key::PageDown => seq("\x1b[6~"),
        Key::F1 => seq("\x1bOP"),
        Key::F2 => seq("\x1bOQ"),
        Key::F3 => seq("\x1bOR"),
        Key::F4 => seq("\x1bOS"),
        Key::F5 => seq("\x1b[15~"),
        Key::F6 => seq("\x1b[17~"),
        Key::F7 => seq("\x1b[18~"),
        Key::F8 => seq("\x1b[19~"),
        Key::F9 => seq("\x1b[20~"),
        Key::F10 => seq("\x1b[21~"),
        Key::F11 => seq("\x1b[23~"),
        Key::F12 => seq("\x1b[24~"),
        _ => None,
    }
}

/// Collects a frame's worth of keyboard input. Command/super combinations are
/// left alone so they stay available as app shortcuts.
pub fn keyboard_bytes(events: &[Event], application_cursor: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for event in events {
        match event {
            Event::Text(text) => out.extend_from_slice(text.as_bytes()),
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                if modifiers.mac_cmd || modifiers.command {
                    continue;
                }
                if let Some(bytes) = key_bytes(*key, modifiers, application_cursor) {
                    out.extend_from_slice(&bytes);
                }
            }
            _ => {}
        }
    }
    out
}

#[derive(Clone, Copy)]
pub enum MouseEvent {
    Press,
    Release,
    WheelUp,
    WheelDown,
}

/// Encodes a mouse event at a 0-based cell, if the remote asked for mouse
/// reporting at all.
pub fn mouse_bytes(
    screen: &vt100::Screen,
    event: MouseEvent,
    col: u16,
    row: u16,
) -> Option<Vec<u8>> {
    if screen.mouse_protocol_mode() == MouseProtocolMode::None {
        return None;
    }
    let (button, release) = match event {
        MouseEvent::Press => (0u8, false),
        MouseEvent::Release => (0, true),
        MouseEvent::WheelUp => (64, false),
        MouseEvent::WheelDown => (65, false),
    };
    // Terminals count from 1.
    let (c, r) = (u32::from(col) + 1, u32::from(row) + 1);
    match screen.mouse_protocol_encoding() {
        MouseProtocolEncoding::Sgr => {
            Some(format!("\x1b[<{button};{c};{r}{}", if release { 'm' } else { 'M' }).into_bytes())
        }
        _ => {
            // The original encoding tops out at column/row 223.
            if c > 223 || r > 223 {
                return None;
            }
            let button = if release { 3 } else { button };
            Some(vec![
                0x1b,
                b'[',
                b'M',
                32 + button,
                32 + c as u8,
                32 + r as u8,
            ])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU16;

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn keys(events: &[Event]) -> Vec<u8> {
        keyboard_bytes(events, false)
    }

    /// A screen that has sent the given mode switches.
    fn screen_after(setup: &str) -> vt100::Parser {
        let n = |v| NonZeroU16::new(v).unwrap();
        let mut parser = vt100::Parser::new(n(24), n(300), 0);
        parser.process(setup.as_bytes());
        parser
    }

    // ------------------------------------------------------------ keyboard

    #[test]
    fn typed_text_is_sent_as_utf8() {
        assert_eq!(keys(&[Event::Text("hé ✓".into())]), "hé ✓".as_bytes());
    }

    #[test]
    fn letter_keys_alone_send_nothing_because_text_carries_them() {
        assert_eq!(keys(&[press(Key::A, Modifiers::NONE)]), b"");
        assert_eq!(keys(&[press(Key::A, Modifiers::SHIFT)]), b"");
    }

    #[test]
    fn arrows_follow_the_cursor_key_mode() {
        let arrows = [
            (Key::ArrowUp, 'A'),
            (Key::ArrowDown, 'B'),
            (Key::ArrowRight, 'C'),
            (Key::ArrowLeft, 'D'),
        ];
        for (key, c) in arrows {
            let event = [press(key, Modifiers::NONE)];
            assert_eq!(
                keyboard_bytes(&event, false),
                format!("\x1b[{c}").as_bytes()
            );
            assert_eq!(keyboard_bytes(&event, true), format!("\x1bO{c}").as_bytes());
        }
    }

    #[test]
    fn special_keys_send_their_xterm_sequences() {
        let table: [(Key, &str); 24] = [
            (Key::Enter, "\r"),
            (Key::Escape, "\x1b"),
            (Key::Tab, "\t"),
            (Key::Backspace, "\x7f"),
            (Key::Delete, "\x1b[3~"),
            (Key::Insert, "\x1b[2~"),
            (Key::Home, "\x1b[H"),
            (Key::End, "\x1b[F"),
            (Key::PageUp, "\x1b[5~"),
            (Key::PageDown, "\x1b[6~"),
            (Key::F1, "\x1bOP"),
            (Key::F2, "\x1bOQ"),
            (Key::F3, "\x1bOR"),
            (Key::F4, "\x1bOS"),
            (Key::F5, "\x1b[15~"),
            (Key::F6, "\x1b[17~"),
            (Key::F7, "\x1b[18~"),
            (Key::F8, "\x1b[19~"),
            (Key::F9, "\x1b[20~"),
            (Key::F10, "\x1b[21~"),
            (Key::F11, "\x1b[23~"),
            (Key::F12, "\x1b[24~"),
            (Key::F13, ""),
            (Key::Space, ""),
        ];
        for (key, expected) in table {
            assert_eq!(
                keys(&[press(key, Modifiers::NONE)]),
                expected.as_bytes(),
                "{key:?}"
            );
        }
    }

    #[test]
    fn ctrl_letters_become_control_bytes() {
        assert_eq!(keys(&[press(Key::A, Modifiers::CTRL)]), [1]);
        assert_eq!(keys(&[press(Key::C, Modifiers::CTRL)]), [3]);
        assert_eq!(keys(&[press(Key::Z, Modifiers::CTRL)]), [26]);
    }

    #[test]
    fn ctrl_leaves_other_keys_as_they_are() {
        assert_eq!(keys(&[press(Key::ArrowUp, Modifiers::CTRL)]), b"\x1b[A");
        assert_eq!(keys(&[press(Key::Enter, Modifiers::CTRL)]), b"\r");
        assert_eq!(keys(&[press(Key::Num1, Modifiers::CTRL)]), b"");
    }

    #[test]
    fn ctrl_with_alt_is_not_a_control_byte() {
        assert_eq!(
            keys(&[press(Key::C, Modifiers::CTRL | Modifiers::ALT)]),
            b""
        );
    }

    #[test]
    fn command_shortcuts_stay_with_the_app() {
        for modifiers in [Modifiers::COMMAND, Modifiers::MAC_CMD] {
            assert_eq!(keys(&[press(Key::W, modifiers)]), b"");
            assert_eq!(keys(&[press(Key::ArrowLeft, modifiers)]), b"");
        }
    }

    #[test]
    fn released_keys_send_nothing() {
        let release = Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(keys(&[release]), b"");
    }

    #[test]
    fn a_frames_events_are_sent_in_order() {
        let events = [
            Event::Text("q".into()),
            press(Key::Enter, Modifiers::NONE),
            press(Key::C, Modifiers::CTRL),
        ];
        assert_eq!(keys(&events), b"q\r\x03");
    }

    // --------------------------------------------------------------- mouse

    #[test]
    fn no_mouse_bytes_until_the_program_asks() {
        let parser = screen_after("");
        assert_eq!(mouse_bytes(parser.screen(), MouseEvent::Press, 0, 0), None);
    }

    #[test]
    fn the_original_encoding_offsets_everything_by_32() {
        let parser = screen_after("\x1b[?1000h");
        let screen = parser.screen();
        assert_eq!(
            mouse_bytes(screen, MouseEvent::Press, 0, 0),
            Some(b"\x1b[M\x20\x21\x21".to_vec())
        );
        assert_eq!(
            mouse_bytes(screen, MouseEvent::Release, 4, 2),
            Some(b"\x1b[M\x23\x25\x23".to_vec())
        );
        assert_eq!(
            mouse_bytes(screen, MouseEvent::WheelUp, 0, 0),
            Some(vec![0x1b, b'[', b'M', 96, 33, 33])
        );
        assert_eq!(
            mouse_bytes(screen, MouseEvent::WheelDown, 0, 0),
            Some(vec![0x1b, b'[', b'M', 97, 33, 33])
        );
    }

    #[test]
    fn the_original_encoding_drops_cells_past_223() {
        let parser = screen_after("\x1b[?1000h");
        let screen = parser.screen();
        assert_eq!(
            mouse_bytes(screen, MouseEvent::Press, 222, 0),
            Some(vec![0x1b, b'[', b'M', 32, 255, 33])
        );
        assert_eq!(mouse_bytes(screen, MouseEvent::Press, 223, 0), None);
        assert_eq!(mouse_bytes(screen, MouseEvent::Press, 0, 223), None);
    }

    #[test]
    fn sgr_encoding_names_buttons_and_cells_in_decimal() {
        let parser = screen_after("\x1b[?1000h\x1b[?1006h");
        let screen = parser.screen();
        let sgr = |event, col, row| {
            String::from_utf8(mouse_bytes(screen, event, col, row).unwrap()).unwrap()
        };
        assert_eq!(sgr(MouseEvent::Press, 4, 2), "\x1b[<0;5;3M");
        assert_eq!(sgr(MouseEvent::Release, 4, 2), "\x1b[<0;5;3m");
        assert_eq!(sgr(MouseEvent::WheelUp, 0, 0), "\x1b[<64;1;1M");
        assert_eq!(sgr(MouseEvent::WheelDown, 0, 0), "\x1b[<65;1;1M");
        assert_eq!(sgr(MouseEvent::Press, 299, 23), "\x1b[<0;300;24M");
    }
}
