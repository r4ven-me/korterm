//! Mouse reporting for programs that ask the terminal for mouse events.

use alacritty_terminal::term::TermMode;
use korterm_core::Session;

/// A mouse button as terminal mouse protocols name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

/// Modifier keys held during a mouse event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl Modifiers {
    fn bits(self) -> u8 {
        u8::from(self.shift) * 4 + u8::from(self.alt) * 8 + u8::from(self.ctrl) * 16
    }
}

/// Whether the program asked for any mouse reporting at all.
pub fn reporting(mode: TermMode) -> bool {
    mode.intersects(TermMode::MOUSE_MODE)
}

/// Bytes for a button press. `col` and `row` are zero-based screen cells.
pub fn press_bytes(
    session: &Session,
    button: Button,
    modifiers: Modifiers,
    col: usize,
    row: usize,
) -> Option<Vec<u8>> {
    let mode = session.with_term(|term| *term.mode());
    if !reporting(mode) {
        return None;
    }
    let (col, row) = (protocol_cell(col), protocol_cell(row));
    if !legacy_can_encode(mode, col, row) {
        return None;
    }
    Some(encode(
        mode,
        button_code(button, modifiers),
        col,
        row,
        false,
    ))
}

/// Bytes for a button release. Wheel buttons have no release event.
/// `col` and `row` are zero-based screen cells.
pub fn release_bytes(
    session: &Session,
    button: Button,
    modifiers: Modifiers,
    col: usize,
    row: usize,
) -> Option<Vec<u8>> {
    let mode = session.with_term(|term| *term.mode());
    if !reporting(mode) {
        return None;
    }
    let code = match button {
        Button::Left | Button::Middle | Button::Right => button_code(button, modifiers),
        Button::WheelUp | Button::WheelDown => return None,
    };
    let (col, row) = (protocol_cell(col), protocol_cell(row));
    if !legacy_can_encode(mode, col, row) {
        return None;
    }
    Some(encode(mode, code, col, row, true))
}

/// Bytes for pointer motion. `button` is the held button, or `None` for mode 1003 hover motion.
/// `col` and `row` are zero-based screen cells.
pub fn motion_bytes(
    session: &Session,
    button: Option<Button>,
    modifiers: Modifiers,
    col: usize,
    row: usize,
) -> Option<Vec<u8>> {
    let mode = session.with_term(|term| *term.mode());
    let allowed = match button {
        Some(Button::Left | Button::Middle | Button::Right) => {
            mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
        }
        Some(Button::WheelUp | Button::WheelDown) => false,
        None => mode.contains(TermMode::MOUSE_MOTION),
    };
    if !reporting(mode) || !allowed {
        return None;
    }
    let code = match button {
        Some(button) => 32 + button_code(button, modifiers),
        None => 35 + modifiers.bits(),
    };
    let (col, row) = (protocol_cell(col), protocol_cell(row));
    if !legacy_can_encode(mode, col, row) {
        return None;
    }
    Some(encode(mode, code, col, row, false))
}

/// Terminal mouse protocols number screen cells from one.
fn protocol_cell(cell: usize) -> usize {
    cell.saturating_add(1)
}

/// The original byte protocol cannot name cells past 223; SGR and UTF-8 modes can.
fn legacy_can_encode(mode: TermMode, col: usize, row: usize) -> bool {
    mode.intersects(TermMode::SGR_MOUSE | TermMode::UTF8_MOUSE) || (col <= 223 && row <= 223)
}

fn button_code(button: Button, modifiers: Modifiers) -> u8 {
    let base = match button {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
        Button::WheelUp => 64,
        Button::WheelDown => 65,
    };
    base + modifiers.bits()
}

fn encode(mode: TermMode, code: u8, col: usize, row: usize, release: bool) -> Vec<u8> {
    if mode.contains(TermMode::SGR_MOUSE) {
        let final_byte = if release { 'm' } else { 'M' };
        return format!("\x1b[<{code};{col};{row}{final_byte}").into_bytes();
    }

    let mut out = b"\x1b[M".to_vec();
    let code = if release { 3 + (code & 0x1c) } else { code };
    out.push(32 + code);
    if mode.contains(TermMode::UTF8_MOUSE) {
        push_utf8_coord(&mut out, col);
        push_utf8_coord(&mut out, row);
    } else {
        out.push(legacy_coord(col));
        out.push(legacy_coord(row));
    }
    out
}

fn legacy_coord(coord: usize) -> u8 {
    coord.saturating_add(32).min(255) as u8
}

fn push_utf8_coord(out: &mut Vec<u8>, coord: usize) {
    let value = coord.saturating_add(32).min(0x10ffff) as u32;
    if value <= 0x7f {
        out.push(value as u8);
    } else if let Some(c) = char::from_u32(value) {
        let mut buf = [0; 4];
        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
    } else {
        out.push(b'?');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sgr() -> TermMode {
        TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE
    }

    #[test]
    fn screen_cells_are_reported_one_based() {
        assert_eq!(protocol_cell(0), 1);
        assert_eq!(protocol_cell(79), 80);
        assert_eq!(protocol_cell(usize::MAX), usize::MAX);
    }

    #[test]
    fn legacy_mode_refuses_cells_past_one_byte() {
        let mode = TermMode::MOUSE_REPORT_CLICK;
        assert!(legacy_can_encode(mode, 223, 223));
        assert!(!legacy_can_encode(mode, 224, 1));
        assert!(legacy_can_encode(mode | TermMode::UTF8_MOUSE, 1000, 1000));
        assert!(legacy_can_encode(mode | TermMode::SGR_MOUSE, 1000, 1000));
    }

    #[test]
    fn sgr_press_carries_button_modifiers_and_cell() {
        assert_eq!(
            encode(
                sgr(),
                button_code(
                    Button::Left,
                    Modifiers {
                        ctrl: true,
                        ..Modifiers::default()
                    }
                ),
                3,
                4,
                false
            ),
            b"\x1b[<16;3;4M".to_vec()
        );
    }

    #[test]
    fn sgr_release_uses_lowercase_final_byte() {
        assert_eq!(
            encode(
                sgr(),
                button_code(
                    Button::Right,
                    Modifiers {
                        shift: true,
                        ..Modifiers::default()
                    }
                ),
                7,
                8,
                true
            ),
            b"\x1b[<6;7;8m".to_vec()
        );
    }

    #[test]
    fn sgr_motion_adds_the_motion_bit() {
        assert_eq!(
            encode(
                sgr(),
                32 + button_code(
                    Button::Left,
                    Modifiers {
                        alt: true,
                        ..Modifiers::default()
                    }
                ),
                2,
                5,
                false
            ),
            b"\x1b[<40;2;5M".to_vec()
        );
    }

    #[test]
    fn legacy_protocol_uses_offset_bytes() {
        let mode = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(
            encode(
                mode,
                button_code(Button::Left, Modifiers::default()),
                1,
                1,
                false
            ),
            b"\x1b[M\x20\x21\x21".to_vec()
        );
        assert_eq!(
            encode(
                mode,
                button_code(Button::Left, Modifiers::default()),
                1,
                1,
                true
            ),
            b"\x1b[M\x23\x21\x21".to_vec()
        );
    }

    #[test]
    fn legacy_protocol_clamps_coordinates_to_one_byte() {
        let mode = TermMode::MOUSE_REPORT_CLICK;
        let out = encode(
            mode,
            button_code(Button::Left, Modifiers::default()),
            500,
            500,
            false,
        );
        assert_eq!(out, b"\x1b[M\x20\xff\xff".to_vec());
    }

    #[test]
    fn utf8_protocol_encodes_large_coordinates_as_utf8() {
        let mode = TermMode::MOUSE_REPORT_CLICK | TermMode::UTF8_MOUSE;
        let out = encode(
            mode,
            button_code(Button::Left, Modifiers::default()),
            100,
            200,
            false,
        );
        assert_eq!(out, b"\x1b[M\x20\xc2\x84\xc3\xa8".to_vec());
    }

    #[test]
    fn wheel_buttons_use_the_wheel_codes() {
        assert_eq!(
            encode(
                sgr(),
                button_code(Button::WheelUp, Modifiers::default()),
                1,
                1,
                false
            ),
            b"\x1b[<64;1;1M".to_vec()
        );
        assert_eq!(
            encode(
                sgr(),
                button_code(Button::WheelDown, Modifiers::default()),
                1,
                1,
                false
            ),
            b"\x1b[<65;1;1M".to_vec()
        );
    }
}
