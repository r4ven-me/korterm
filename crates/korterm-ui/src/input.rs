//! Translates GDK key events into the byte sequences a terminal expects.

use gtk4::gdk::{self, Key, ModifierType};
use gtk4::prelude::DisplayExtManual;

/// The http or https URL under column `col` of `line`, if any.
/// Other schemes (file:, javascript:, custom handlers) are never returned.
pub fn url_at(line: &str, col: usize) -> Option<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut start = 0;
    while start < chars.len() {
        if chars[start].is_whitespace() {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < chars.len() && !chars[end].is_whitespace() {
            end += 1;
        }
        if (start..end).contains(&col) {
            let token: String = chars[start..end].iter().collect();
            return http_url(&token);
        }
        start = end;
    }
    None
}

fn http_url(token: &str) -> Option<String> {
    // Brackets and quotes often wrap a URL in prose.
    let token = token.trim_start_matches(['(', '[', '<', '"', '\'']);
    let token = token.trim_end_matches(['.', ',', ';', ':', ')', ']', '>', '"', '\'']);
    let rest = token
        .strip_prefix("https://")
        .or_else(|| token.strip_prefix("http://"))?;
    // Control and invisible characters would hide part of the URL from the reader.
    if token.chars().any(|c| c.is_control() || is_invisible(c)) {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    // `user@host` makes the visible text disagree with the host the browser opens.
    if host.is_empty() || host.contains('@') {
        return None;
    }
    Some(token.to_string())
}

/// Zero-width and bidirectional control characters that can disguise a URL.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// Removes spaces at the end of each line, as most terminals do when copying.
pub fn trim_trailing_spaces(text: &str) -> String {
    text.split('\n')
        .map(|line| line.trim_end_matches(' '))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The Latin key on the same hardware key as `keyval`, so Ctrl+letter and shortcuts work in any
/// keyboard layout: a Cyrillic letter on the D key gives `d`. The keymap lists the keys of every
/// layout a hardware key produces, and the level follows Shift, so Shift gives `D`.
pub fn latin_keyval(display: &gdk::Display, keycode: u32, keyval: Key, state: ModifierType) -> Key {
    if keyval.to_unicode().is_some_and(|c| c.is_ascii()) {
        return keyval;
    }
    let Some(entries) = display.map_keycode(keycode) else {
        return keyval;
    };
    let candidates: Vec<(i32, Key)> = entries
        .into_iter()
        .filter(|(_, key)| key.to_unicode().is_some_and(|c| c.is_ascii_graphic()))
        .map(|(entry, key)| (entry.level(), key))
        .collect();
    pick_latin(&candidates, state.contains(ModifierType::SHIFT_MASK)).unwrap_or(keyval)
}

/// Chooses among the Latin keys of one hardware key: the level that matches Shift when there is
/// one, otherwise the first.
fn pick_latin(candidates: &[(i32, Key)], shifted: bool) -> Option<Key> {
    let wanted = i32::from(shifted);
    candidates
        .iter()
        .find(|(level, _)| *level == wanted)
        .or_else(|| candidates.first())
        .map(|(_, key)| *key)
}

/// Bytes to send to the PTY for a key press. `latin` is the Latin key of the same hardware key
/// (see `latin_keyval`), so Ctrl+letter gives the same control code in every layout.
/// `app_cursor` selects the `ESC O` cursor-key form.
pub fn key_bytes(key: Key, latin: Key, state: ModifierType, app_cursor: bool) -> Option<Vec<u8>> {
    let shift = state.contains(ModifierType::SHIFT_MASK);
    let alt = state.contains(ModifierType::ALT_MASK);
    let ctrl = state.contains(ModifierType::CONTROL_MASK);
    if ctrl {
        let ctrl_byte = if let Some(letter) = latin.to_unicode().filter(|c| c.is_ascii_alphabetic())
        {
            Some(letter.to_ascii_lowercase() as u8 & 0x1f)
        } else {
            match latin {
                Key::space | Key::at => Some(0x00),
                Key::bracketleft => Some(0x1b),
                Key::backslash => Some(0x1c),
                Key::bracketright => Some(0x1d),
                Key::asciicircum => Some(0x1e),
                Key::underscore | Key::slash => Some(0x1f),
                _ => None,
            }
        };
        if let Some(byte) = ctrl_byte {
            return Some(if alt { vec![0x1b, byte] } else { vec![byte] });
        }
    }
    // xterm's modifier parameter for navigation and function keys: 1 (none) plus Shift(1),
    // Alt(2), Ctrl(4). Alacritty encodes it the same way, so a shell bound to `\e[1;5D` for
    // Ctrl+Left (backward word) or mc handling Shift+F4 behaves the same in both terminals.
    let modifier = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    // A modified cursor key always uses the CSI form, even in application cursor mode: SS3
    // (`ESC O`) has no parameter slot for a modifier, and xterm and alacritty both fall back
    // to CSI for it.
    let cursor_key = |final_byte: u8| -> Vec<u8> {
        if modifier == 1 {
            if app_cursor {
                vec![0x1b, b'O', final_byte]
            } else {
                vec![0x1b, b'[', final_byte]
            }
        } else {
            let mut bytes = format!("\x1b[1;{modifier}").into_bytes();
            bytes.push(final_byte);
            bytes
        }
    };
    let ss3_key = |final_byte: u8| -> Vec<u8> {
        if modifier == 1 {
            vec![0x1b, b'O', final_byte]
        } else {
            format!("\x1b[1;{modifier}{}", final_byte as char).into_bytes()
        }
    };
    let tilde_key = |code: u8| -> Vec<u8> {
        if modifier == 1 {
            format!("\x1b[{code}~").into_bytes()
        } else {
            format!("\x1b[{code};{modifier}~").into_bytes()
        }
    };
    let bytes = match key {
        Key::Return | Key::KP_Enter => {
            if alt {
                b"\x1b\r".to_vec()
            } else {
                b"\r".to_vec()
            }
        }
        Key::BackSpace => {
            let byte = if ctrl { 0x08 } else { 0x7f };
            if alt {
                vec![0x1b, byte]
            } else {
                vec![byte]
            }
        }
        Key::Tab if shift => {
            if alt {
                b"\x1b\x1b[Z".to_vec()
            } else {
                b"\x1b[Z".to_vec()
            }
        }
        Key::ISO_Left_Tab => {
            if alt {
                b"\x1b\x1b[Z".to_vec()
            } else {
                b"\x1b[Z".to_vec()
            }
        }
        Key::Tab => {
            if alt {
                b"\x1b\t".to_vec()
            } else {
                b"\t".to_vec()
            }
        }
        Key::Escape => {
            if alt {
                b"\x1b\x1b".to_vec()
            } else {
                vec![0x1b]
            }
        }
        Key::Up | Key::KP_Up => cursor_key(b'A'),
        Key::Down | Key::KP_Down => cursor_key(b'B'),
        Key::Right | Key::KP_Right => cursor_key(b'C'),
        Key::Left | Key::KP_Left => cursor_key(b'D'),
        Key::Home | Key::KP_Home => cursor_key(b'H'),
        Key::End | Key::KP_End => cursor_key(b'F'),
        Key::Insert | Key::KP_Insert => tilde_key(2),
        Key::Delete | Key::KP_Delete => tilde_key(3),
        Key::Page_Up | Key::KP_Page_Up => tilde_key(5),
        Key::Page_Down | Key::KP_Page_Down => tilde_key(6),
        Key::F1 | Key::KP_F1 => ss3_key(b'P'),
        Key::F2 | Key::KP_F2 => ss3_key(b'Q'),
        Key::F3 | Key::KP_F3 => ss3_key(b'R'),
        Key::F4 | Key::KP_F4 => ss3_key(b'S'),
        Key::F5 => tilde_key(15),
        Key::F6 => tilde_key(17),
        Key::F7 => tilde_key(18),
        Key::F8 => tilde_key(19),
        Key::F9 => tilde_key(20),
        Key::F10 => tilde_key(21),
        Key::F11 => tilde_key(23),
        Key::F12 => tilde_key(24),
        _ if alt => {
            let c = latin.to_unicode().or_else(|| key.to_unicode())?;
            if c.is_control() {
                return None;
            }
            let mut out = vec![0x1b];
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            out
        }
        _ => {
            let c = key.to_unicode()?;
            if c.is_control() {
                return None;
            }
            c.to_string().into_bytes()
        }
    };
    Some(bytes)
}

/// XKB keycodes use the same positions on X11 and Wayland. Mapping the physical alphabet keys to
/// their US labels makes terminal control characters independent of the active keyboard layout.
const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &str = "\x1b[201~";

/// Bytes for pasted text. In bracketed-paste mode the text is wrapped in markers so
/// the program can tell it from typing. Embedded end markers are removed, so pasted
/// text cannot close the paste early and run the rest as typed input.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    if !bracketed {
        // Line breaks go out as CR, what Enter sends, as xterm does. Raw LF makes a shell that
        // is not in bracketed mode redraw its prompt for every pasted line.
        return text.replace("\r\n", "\r").replace('\n', "\r").into_bytes();
    }
    let mut body = text.to_string();
    while body.contains(PASTE_END) {
        body = body.replace(PASTE_END, "");
    }
    let mut out = PASTE_START.to_vec();
    out.extend_from_slice(body.as_bytes());
    out.extend_from_slice(PASTE_END.as_bytes());
    out
}

/// Bytes for a quick command. The text goes out as a paste, so in bracketed-paste mode nothing
/// in it runs on its own, even a script of many lines; Enter follows it when `run`. The final
/// line break of the text is not sent: `run` says whether there is one (see `Command::runs_as`).
pub fn quick_bytes(text: &str, bracketed: bool, run: bool) -> Vec<u8> {
    let (body, _) = korterm_quick::split_run(text);
    let mut out = if body.is_empty() {
        Vec::new()
    } else {
        paste_bytes(body, bracketed)
    };
    if run {
        out.push(b'\r');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_letter_maps_to_control_code() {
        assert_eq!(
            key_bytes(Key::c, Key::c, ModifierType::CONTROL_MASK, false),
            Some(vec![0x03])
        );
    }

    #[test]
    fn ctrl_letter_uses_the_latin_key_of_the_hardware_key() {
        // Ctrl+D on a Cyrillic layout: the key is 'в', the Latin key on that hardware key is 'd'.
        assert_eq!(
            key_bytes(Key::Cyrillic_ve, Key::d, ModifierType::CONTROL_MASK, false),
            Some(vec![0x04])
        );
    }

    #[test]
    fn latin_key_follows_shift_level() {
        let candidates = [(0, Key::d), (1, Key::D)];
        assert_eq!(pick_latin(&candidates, false), Some(Key::d));
        assert_eq!(pick_latin(&candidates, true), Some(Key::D));
    }

    #[test]
    fn latin_key_falls_back_to_the_first_candidate() {
        assert_eq!(pick_latin(&[(0, Key::d)], true), Some(Key::d));
        assert_eq!(pick_latin(&[], false), None);
    }

    #[test]
    fn cursor_keys_switch_form_in_app_cursor_mode() {
        assert_eq!(
            key_bytes(Key::Up, Key::Up, ModifierType::empty(), false),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            key_bytes(Key::Up, Key::Up, ModifierType::empty(), true),
            Some(b"\x1bOA".to_vec())
        );
    }

    #[test]
    fn ctrl_arrow_carries_the_modifier_for_word_jump() {
        assert_eq!(
            key_bytes(Key::Left, Key::Left, ModifierType::CONTROL_MASK, false),
            Some(b"\x1b[1;5D".to_vec())
        );
        assert_eq!(
            key_bytes(Key::Right, Key::Right, ModifierType::CONTROL_MASK, false),
            Some(b"\x1b[1;5C".to_vec())
        );
        // Application cursor mode has no room for a modifier, so a modified key still uses CSI.
        assert_eq!(
            key_bytes(Key::Right, Key::Right, ModifierType::CONTROL_MASK, true),
            Some(b"\x1b[1;5C".to_vec())
        );
    }

    #[test]
    fn shift_and_alt_arrows_carry_their_own_modifier() {
        assert_eq!(
            key_bytes(Key::Up, Key::Up, ModifierType::SHIFT_MASK, false),
            Some(b"\x1b[1;2A".to_vec())
        );
        assert_eq!(
            key_bytes(Key::Down, Key::Down, ModifierType::ALT_MASK, false),
            Some(b"\x1b[1;3B".to_vec())
        );
        assert_eq!(
            key_bytes(
                Key::Left,
                Key::Left,
                ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK,
                false
            ),
            Some(b"\x1b[1;6D".to_vec())
        );
    }

    #[test]
    fn modified_tilde_keys_carry_the_modifier_too() {
        assert_eq!(
            key_bytes(Key::Delete, Key::Delete, ModifierType::CONTROL_MASK, false),
            Some(b"\x1b[3;5~".to_vec())
        );
        assert_eq!(
            key_bytes(Key::Page_Up, Key::Page_Up, ModifierType::empty(), false),
            Some(b"\x1b[5~".to_vec())
        );
        assert_eq!(
            key_bytes(
                Key::Page_Down,
                Key::Page_Down,
                ModifierType::CONTROL_MASK,
                false
            ),
            Some(b"\x1b[6;5~".to_vec())
        );
    }

    #[test]
    fn plain_text_is_utf8() {
        assert_eq!(
            key_bytes(Key::z, Key::z, ModifierType::empty(), false),
            Some(b"z".to_vec())
        );
    }

    #[test]
    fn function_keys_emit_xterm_sequences() {
        let plain = [
            (Key::F1, b"\x1bOP".as_slice()),
            (Key::F2, b"\x1bOQ".as_slice()),
            (Key::F3, b"\x1bOR".as_slice()),
            (Key::F4, b"\x1bOS".as_slice()),
            (Key::F5, b"\x1b[15~".as_slice()),
            (Key::F6, b"\x1b[17~".as_slice()),
            (Key::F7, b"\x1b[18~".as_slice()),
            (Key::F8, b"\x1b[19~".as_slice()),
            (Key::F9, b"\x1b[20~".as_slice()),
            (Key::F10, b"\x1b[21~".as_slice()),
            (Key::F11, b"\x1b[23~".as_slice()),
            (Key::F12, b"\x1b[24~".as_slice()),
        ];
        for (key, expected) in plain {
            assert_eq!(
                key_bytes(key, key, ModifierType::empty(), false),
                Some(expected.to_vec()),
                "plain {key:?}"
            );
        }
        assert_eq!(
            key_bytes(Key::F4, Key::F4, ModifierType::SHIFT_MASK, false),
            Some(b"\x1b[1;2S".to_vec())
        );
        assert_eq!(
            key_bytes(Key::F5, Key::F5, ModifierType::SHIFT_MASK, false),
            Some(b"\x1b[15;2~".to_vec())
        );
        assert_eq!(
            key_bytes(Key::F1, Key::F1, ModifierType::CONTROL_MASK, false),
            Some(b"\x1b[1;5P".to_vec())
        );
        assert_eq!(
            key_bytes(Key::F10, Key::F10, ModifierType::ALT_MASK, false),
            Some(b"\x1b[21;3~".to_vec())
        );
    }

    #[test]
    fn tui_navigation_alt_and_ctrl_special_keys() {
        assert_eq!(
            key_bytes(Key::Insert, Key::Insert, ModifierType::empty(), false),
            Some(b"\x1b[2~".to_vec())
        );
        assert_eq!(
            key_bytes(
                Key::ISO_Left_Tab,
                Key::ISO_Left_Tab,
                ModifierType::SHIFT_MASK,
                false
            ),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(
            key_bytes(Key::Tab, Key::Tab, ModifierType::SHIFT_MASK, false),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(
            key_bytes(Key::Return, Key::Return, ModifierType::ALT_MASK, false),
            Some(b"\x1b\r".to_vec())
        );
        assert_eq!(
            key_bytes(
                Key::BackSpace,
                Key::BackSpace,
                ModifierType::ALT_MASK,
                false
            ),
            Some(b"\x1b\x7f".to_vec())
        );
        assert_eq!(
            key_bytes(
                Key::BackSpace,
                Key::BackSpace,
                ModifierType::CONTROL_MASK,
                false
            ),
            Some(vec![0x08])
        );
        assert_eq!(
            key_bytes(Key::Cyrillic_es, Key::c, ModifierType::ALT_MASK, false),
            Some(b"\x1bc".to_vec())
        );
        assert_eq!(
            key_bytes(Key::space, Key::space, ModifierType::CONTROL_MASK, false),
            Some(vec![0x00])
        );
        assert_eq!(
            key_bytes(
                Key::bracketleft,
                Key::bracketleft,
                ModifierType::CONTROL_MASK,
                false
            ),
            Some(vec![0x1b])
        );
    }

    #[test]
    fn paste_is_raw_without_bracketed_mode() {
        assert_eq!(paste_bytes("ls\n", false), b"ls\r".to_vec());
        assert_eq!(paste_bytes("a\r\nb\nc", false), b"a\rb\rc".to_vec());
    }

    #[test]
    fn paste_is_wrapped_in_bracketed_mode() {
        assert_eq!(paste_bytes("ls", true), b"\x1b[200~ls\x1b[201~".to_vec());
    }

    #[test]
    fn embedded_end_marker_cannot_end_paste_early() {
        let evil = "a\x1b[201~rm -rf x\x1b[20\x1b[201~1~";
        let out = paste_bytes(evil, true);
        let end_markers = out.windows(6).filter(|w| *w == b"\x1b[201~").count();
        assert_eq!(end_markers, 1);
        assert!(out.ends_with(b"\x1b[201~"));
    }

    /// The bytes a command sends with the Enter its text asks for, as a click sends it.
    fn as_written(text: &str, bracketed: bool) -> Vec<u8> {
        quick_bytes(text, bracketed, korterm_quick::split_run(text).1)
    }

    #[test]
    fn quick_command_runs_only_with_a_final_line_break() {
        assert_eq!(as_written("ls\n", false), b"ls\r".to_vec());
        assert_eq!(as_written("ls\r\n", false), b"ls\r".to_vec());
        assert_eq!(as_written("cd /tmp", false), b"cd /tmp".to_vec());
        assert_eq!(as_written("ls\n", true), b"\x1b[200~ls\x1b[201~\r".to_vec());
        assert_eq!(
            as_written("cd /tmp", true),
            b"\x1b[200~cd /tmp\x1b[201~".to_vec()
        );
    }

    #[test]
    fn quick_script_is_one_paste_and_runs_after_it() {
        assert_eq!(
            as_written("a\nb\n", true),
            b"\x1b[200~a\nb\x1b[201~\r".to_vec()
        );
        assert_eq!(as_written("a\nb", true), b"\x1b[200~a\nb\x1b[201~".to_vec());
        // Without bracketed mode lines are typed one by one; only the last waits.
        assert_eq!(as_written("a\nb", false), b"a\rb".to_vec());
        assert_eq!(as_written("a\nb\n", false), b"a\rb\r".to_vec());
    }

    #[test]
    fn quick_enter_can_be_forced_or_left_out() {
        assert_eq!(
            quick_bytes("ls\n", true, false),
            b"\x1b[200~ls\x1b[201~".to_vec()
        );
        assert_eq!(quick_bytes("ls\n", false, false), b"ls".to_vec());
        assert_eq!(quick_bytes("ls", false, true), b"ls\r".to_vec());
        assert_eq!(
            quick_bytes("ls", true, true),
            b"\x1b[200~ls\x1b[201~\r".to_vec()
        );
    }

    #[test]
    fn quick_line_break_alone_is_enter_and_markers_are_stripped() {
        assert_eq!(as_written("\n", true), b"\r".to_vec());
        assert_eq!(quick_bytes("\n", true, false), Vec::<u8>::new());
        let out = as_written("a\x1b[201~b\n", true);
        assert_eq!(out.windows(6).filter(|w| *w == b"\x1b[201~").count(), 1);
        assert!(out.ends_with(b"\x1b[201~\r"));
    }

    #[test]
    fn trailing_spaces_are_trimmed_per_line() {
        assert_eq!(trim_trailing_spaces("ab  \ncd \n"), "ab\ncd\n");
        assert_eq!(trim_trailing_spaces("  lead"), "  lead");
    }

    #[test]
    fn url_under_cursor_is_found_and_trimmed() {
        let line = "see (https://example.com/a?b=1). now";
        assert_eq!(
            url_at(line, 8).as_deref(),
            Some("https://example.com/a?b=1")
        );
        assert_eq!(url_at(line, 1), None);
    }

    #[test]
    fn only_http_and_https_are_offered() {
        assert_eq!(url_at("file:///etc/passwd", 3), None);
        assert_eq!(url_at("javascript:alert(1)", 3), None);
        assert_eq!(url_at("http://", 2), None);
    }

    #[test]
    fn userinfo_and_invisible_characters_are_refused() {
        assert_eq!(url_at("https://paypal.com@evil.com", 3), None);
        assert_eq!(url_at("https://ex\u{202E}ample.com", 3), None);
        assert_eq!(url_at("https://example.com/\u{200B}x", 3), None);
    }

    #[test]
    fn keypad_alt_tab_and_ctrl_special_keys_encode_xterm_sequences() {
        let none = ModifierType::empty();
        let alt = ModifierType::ALT_MASK;
        let shift = ModifierType::SHIFT_MASK;
        let ctrl = ModifierType::CONTROL_MASK;

        let enc = |key, state| key_bytes(key, key, state, false);

        assert_eq!(enc(Key::KP_F1, none), Some(b"\x1bOP".to_vec()));
        assert_eq!(enc(Key::KP_F2, none), Some(b"\x1bOQ".to_vec()));
        assert_eq!(enc(Key::KP_F3, none), Some(b"\x1bOR".to_vec()));
        assert_eq!(enc(Key::KP_F4, none), Some(b"\x1bOS".to_vec()));
        assert_eq!(enc(Key::KP_Up, none), Some(b"\x1b[A".to_vec()));
        assert_eq!(enc(Key::KP_Down, none), Some(b"\x1b[B".to_vec()));
        assert_eq!(enc(Key::KP_Right, none), Some(b"\x1b[C".to_vec()));
        assert_eq!(enc(Key::KP_Left, none), Some(b"\x1b[D".to_vec()));
        assert_eq!(enc(Key::KP_Home, none), Some(b"\x1b[H".to_vec()));
        assert_eq!(enc(Key::KP_End, none), Some(b"\x1b[F".to_vec()));
        assert_eq!(enc(Key::KP_Insert, none), Some(b"\x1b[2~".to_vec()));
        assert_eq!(enc(Key::KP_Delete, none), Some(b"\x1b[3~".to_vec()));
        assert_eq!(enc(Key::KP_Page_Up, none), Some(b"\x1b[5~".to_vec()));
        assert_eq!(enc(Key::KP_Page_Down, none), Some(b"\x1b[6~".to_vec()));
        assert_eq!(enc(Key::KP_Enter, none), Some(b"\r".to_vec()));
        assert_eq!(enc(Key::KP_Enter, alt), Some(b"\x1b\r".to_vec()));

        assert_eq!(enc(Key::Tab, alt), Some(b"\x1b\t".to_vec()));
        assert_eq!(enc(Key::Tab, alt | shift), Some(b"\x1b\x1b[Z".to_vec()));
        assert_eq!(enc(Key::ISO_Left_Tab, alt), Some(b"\x1b\x1b[Z".to_vec()));
        assert_eq!(enc(Key::ISO_Left_Tab, shift), Some(b"\x1b[Z".to_vec()));

        assert_eq!(enc(Key::BackSpace, ctrl), Some(vec![0x08]));
        assert_eq!(enc(Key::space, ctrl), Some(vec![0x00]));
        assert_eq!(enc(Key::at, ctrl), Some(vec![0x00]));
        assert_eq!(enc(Key::bracketleft, ctrl), Some(vec![0x1b]));
        assert_eq!(enc(Key::backslash, ctrl), Some(vec![0x1c]));
        assert_eq!(enc(Key::bracketright, ctrl), Some(vec![0x1d]));
        assert_eq!(enc(Key::asciicircum, ctrl), Some(vec![0x1e]));
        assert_eq!(enc(Key::underscore, ctrl), Some(vec![0x1f]));
        assert_eq!(enc(Key::slash, ctrl), Some(vec![0x1f]));
    }
}
