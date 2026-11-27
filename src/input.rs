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
