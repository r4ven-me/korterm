//! Filters `CSI 3 J` (`ED 3`, erase saved scrollback lines) out of terminal output streams.
//!
//! Matches `vte` 0.15's CSI dispatch rules for `ClearMode::Saved`, including leading zeros,
//! extra parameters/subparameters, embedded C0 controls, and ignored bytes.

const MAX_BUF: usize = 256;
const VTE_MAX_PARAMS: usize = 32;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    /// Invariant: `buf` is `[0x1B]` (len 1).
    Esc,
    /// Invariant: `buf` is at most 4 bytes (e.g. `b"\x1b[03"`).
    CsiFirstParam { value: u16, has_digit: bool },
    /// Invariant: `buf` is at most `4 + 31 * 8 = 252 <= MAX_BUF` bytes (each of up to 31 extra
    /// params holds 1 separator, at most 1 leading zero, and at most 6 digits before `u16::MAX`
    /// saturation).
    CsiRest {
        params: usize,
        cur_value: u16,
        cur_has_digit: bool,
    },
}

#[derive(Default)]
pub(crate) struct ScrollbackClearFilter {
    state: State,
    buf: Vec<u8>,
    /// Whether `\x1b\` has already been emitted to terminate any string state interrupted by the
    /// buffered leading `0x1B`.
    prev_terminated: bool,
}

fn is_c0_exec(byte: u8) -> bool {
    matches!(byte, 0x00..=0x17 | 0x19 | 0x1C..=0x1F)
}

fn is_csi_ignored(byte: u8) -> bool {
    byte == 0x7F || byte >= 0x80
}

impl ScrollbackClearFilter {
    pub(crate) fn has_buffered(&self) -> bool {
        !self.buf.is_empty()
    }

    pub(crate) fn buffered_len(&self) -> usize {
        self.buf.len()
    }

    pub(crate) fn flush(&mut self, out: &mut Vec<u8>) {
        if !self.buf.is_empty() {
            out.extend_from_slice(&self.buf);
            self.buf.clear();
        }
        self.state = State::Ground;
        self.prev_terminated = false;
    }

    fn emit_c0(&mut self, byte: u8, out: &mut Vec<u8>) {
        if !self.prev_terminated {
            // Deliver ST before the C0 byte so any active OSC/DCS/SOS/PM/APC string is terminated
            // with ST (matching the withheld leading 0x1B) before vte executes the C0 byte.
            out.extend_from_slice(b"\x1b\\");
            self.prev_terminated = true;
        }
        out.push(byte);
    }

    fn emit_neutralized(&mut self, out: &mut Vec<u8>) {
        // String Terminator (ESC \) is a no-op in ground state in vte 0.15 and cleanly ends
        // any interrupted OSC/DCS/SOS/PM/APC string. Embedded C0 controls were already emitted
        // immediately in their original order after an ST.
        if !self.prev_terminated {
            out.extend_from_slice(b"\x1b\\");
        }
        self.buf.clear();
        self.state = State::Ground;
        self.prev_terminated = false;
    }

    pub(crate) fn filter(&mut self, enabled: bool, input: &[u8], out: &mut Vec<u8>) {
        if !enabled {
            self.flush(out);
            out.extend_from_slice(input);
            return;
        }

        out.reserve(input.len());
        for &byte in input {
            match self.state {
                State::Ground => {
                    if byte == 0x1B {
                        self.buf.push(0x1B);
                        self.state = State::Esc;
                        self.prev_terminated = false;
                    } else {
                        out.push(byte);
                    }
                }
                State::Esc => match byte {
                    b'[' => {
                        self.buf.push(b'[');
                        self.state = State::CsiFirstParam {
                            value: 0,
                            has_digit: false,
                        };
                    }
                    0x1B => {
                        out.extend_from_slice(&self.buf);
                        self.buf.clear();
                        self.buf.push(0x1B);
                        self.prev_terminated = false;
                    }
                    b if is_c0_exec(b) => self.emit_c0(b, out),
                    b if is_csi_ignored(b) => {}
                    _ => {
                        self.flush(out);
                        out.push(byte);
                    }
                },
                State::CsiFirstParam { value, has_digit } => match byte {
                    b'0'..=b'9' => {
                        let next = value
                            .saturating_mul(10)
                            .saturating_add(u16::from(byte - b'0'));
                        if next == 0 || next == 3 {
                            if !(byte == b'0' && value == 0 && has_digit) {
                                self.buf.push(byte);
                            }
                            self.state = State::CsiFirstParam {
                                value: next,
                                has_digit: true,
                            };
                        } else {
                            self.flush(out);
                            out.push(byte);
                        }
                    }
                    b';' | b':' => {
                        if value == 3 {
                            self.buf.push(byte);
                            self.state = State::CsiRest {
                                params: 2,
                                cur_value: 0,
                                cur_has_digit: false,
                            };
                        } else {
                            self.flush(out);
                            out.push(byte);
                        }
                    }
                    b'J' => {
                        if value == 3 {
                            self.emit_neutralized(out);
                        } else {
                            self.flush(out);
                            out.push(byte);
                        }
                    }
                    0x1B => {
                        out.extend_from_slice(&self.buf);
                        self.buf.clear();
                        self.buf.push(0x1B);
                        self.state = State::Esc;
                        self.prev_terminated = false;
                    }
                    b if is_c0_exec(b) => self.emit_c0(b, out),
                    b if is_csi_ignored(b) => {}
                    _ => {
                        self.flush(out);
                        out.push(byte);
                    }
                },
                State::CsiRest {
                    params,
                    cur_value,
                    cur_has_digit,
                } => match byte {
                    b'0'..=b'9' => {
                        if byte == b'0' && cur_value == 0 && cur_has_digit {
                            // Redundant leading zero; vte 0.15 leaves the parameter unchanged.
                        } else if cur_value == u16::MAX {
                            // Already saturated to 65535 as in vte 0.15.
                        } else {
                            let next = cur_value
                                .saturating_mul(10)
                                .saturating_add(u16::from(byte - b'0'));
                            self.buf.push(byte);
                            self.state = State::CsiRest {
                                params,
                                cur_value: next,
                                cur_has_digit: true,
                            };
                        }
                    }
                    b';' | b':' => {
                        let next_params = params + 1;
                        if next_params <= VTE_MAX_PARAMS {
                            self.buf.push(byte);
                            self.state = State::CsiRest {
                                params: next_params,
                                cur_value: 0,
                                cur_has_digit: false,
                            };
                        } else {
                            // vte 0.15 sets `ignoring = true` above 32 params so ansi.rs drops it.
                            self.flush(out);
                            out.push(byte);
                        }
                    }
                    b'J' => {
                        self.emit_neutralized(out);
                    }
                    0x1B => {
                        out.extend_from_slice(&self.buf);
                        self.buf.clear();
                        self.buf.push(0x1B);
                        self.state = State::Esc;
                        self.prev_terminated = false;
                    }
                    b if is_c0_exec(b) => self.emit_c0(b, out),
                    b if is_csi_ignored(b) => {}
                    _ => {
                        self.flush(out);
                        out.push(byte);
                    }
                },
            }
            debug_assert!(self.buf.len() <= MAX_BUF);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(input: &[u8]) -> Vec<u8> {
        let mut filter = ScrollbackClearFilter::default();
        let mut out = Vec::new();
        filter.filter(true, input, &mut out);
        filter.flush(&mut out);
        out
    }

    fn run_byte_by_byte(input: &[u8]) -> Vec<u8> {
        let mut filter = ScrollbackClearFilter::default();
        let mut out = Vec::new();
        for byte in input {
            filter.filter(true, std::slice::from_ref(byte), &mut out);
        }
        filter.flush(&mut out);
        out
    }

    #[test]
    fn neutralizes_csi_3_j_variants() {
        let long_zeros = format!("\x1b[{}3J", "0".repeat(200));
        for input in [
            &b"\x1b[3J"[..],
            &b"\x1b[03J"[..],
            long_zeros.as_bytes(),
            &b"\x1b[3;0J"[..],
            &b"\x1b[3:0J"[..],
        ] {
            assert_eq!(run(input), b"\x1b\\", "input={input:?}");
            assert_eq!(run_byte_by_byte(input), b"\x1b\\", "split input={input:?}");
        }
    }

    #[test]
    fn neutralizes_long_and_padded_csi_3_j_bypasses() {
        let mut trailing_zeros = b"\x1b[3;".to_vec();
        trailing_zeros.extend(std::iter::repeat_n(b'0', 200));
        trailing_zeros.push(b'J');

        let many_params = format!("\x1b[3;{}10000J", "10000;".repeat(30));

        let mut del_after_three = b"\x1b[3".to_vec();
        del_after_three.extend(std::iter::repeat_n(0x7F, 200));
        del_after_three.push(b'J');

        let mut del_before_three = b"\x1b[".to_vec();
        del_before_three.extend(std::iter::repeat_n(0x7F, 200));
        del_before_three.extend_from_slice(b"003J");

        for input in [
            trailing_zeros.as_slice(),
            many_params.as_bytes(),
            del_after_three.as_slice(),
            del_before_three.as_slice(),
        ] {
            assert_eq!(run(input), b"\x1b\\", "input len={}", input.len());
            assert_eq!(
                run_byte_by_byte(input),
                b"\x1b\\",
                "split input len={}",
                input.len()
            );
        }

        let mut bel_padded = b"\x1b".to_vec();
        bel_padded.extend(std::iter::repeat_n(0x07, 200));
        bel_padded.extend_from_slice(b"[3J");
        let mut expected_bel = b"\x1b\\".to_vec();
        expected_bel.extend(std::iter::repeat_n(0x07, 200));
        assert_eq!(run(&bel_padded), expected_bel);
        assert_eq!(run_byte_by_byte(&bel_padded), expected_bel);

        let mut nul_padded = b"\x1b".to_vec();
        nul_padded.extend(std::iter::repeat_n(0x00, 200));
        nul_padded.extend_from_slice(b"[3J");
        let mut expected_nul = b"\x1b\\".to_vec();
        expected_nul.extend(std::iter::repeat_n(0x00, 200));
        assert_eq!(run(&nul_padded), expected_nul);
        assert_eq!(run_byte_by_byte(&nul_padded), expected_nul);
    }

    #[test]
    fn preserves_clear_screen_while_neutralizing_clear_saved() {
        assert_eq!(run(b"\x1b[H\x1b[2J\x1b[3J"), b"\x1b[H\x1b[2J\x1b\\");
        assert_eq!(
            run_byte_by_byte(b"\x1b[H\x1b[2J\x1b[3J"),
            b"\x1b[H\x1b[2J\x1b\\"
        );
    }

    #[test]
    fn preserves_other_escape_sequences() {
        for input in [
            &b"\x1b[J"[..],
            &b"\x1b[0J"[..],
            &b"\x1b[1J"[..],
            &b"\x1b[2J"[..],
            &b"\x1b[3m"[..],
            &b"\x1b[3;31m"[..],
            &b"\x1b[31m"[..],
            &b"\x1b[38;5;208m"[..],
            &b"\x1b[?3J"[..],
            &b"\x1bc"[..],
        ] {
            assert_eq!(run(input), input, "input={input:?}");
            assert_eq!(run_byte_by_byte(input), input, "split input={input:?}");
        }
        assert_eq!(run(b"\x1b[3;00031;9999999m"), b"\x1b[3;031;99999m");
        assert_eq!(
            run_byte_by_byte(b"\x1b[3;00031;9999999m"),
            b"\x1b[3;031;99999m"
        );
    }

    #[test]
    fn preserves_embedded_c0_bytes_in_neutralized_sequence() {
        for (input, expected) in [
            (&b"\x1b[3\rJ"[..], &b"\x1b\\\r"[..]),
            (&b"\x1b]0;title\x1b[3\rJ"[..], &b"\x1b]0;title\x1b\\\r"[..]),
            (
                &b"\x1b]0;title\x1b[3\rm"[..],
                &b"\x1b]0;title\x1b\\\r\x1b[3m"[..],
            ),
            (
                &b"\x1b]52;c;?\x1b[3\x07J"[..],
                &b"\x1b]52;c;?\x1b\\\x07"[..],
            ),
            (&b"\x1bPqdata\x1b[3\rJ"[..], &b"\x1bPqdata\x1b\\\r"[..]),
        ] {
            assert_eq!(run(input), expected, "input={input:?}");
            assert_eq!(run_byte_by_byte(input), expected, "split input={input:?}");
        }
    }

    #[test]
    fn disabling_mid_prefix_flushes_buffered_bytes() {
        let mut filter = ScrollbackClearFilter::default();
        let mut out = Vec::new();
        filter.filter(true, b"\x1b[3", &mut out);
        assert!(out.is_empty());
        assert!(filter.has_buffered());
        filter.filter(false, b"J", &mut out);
        assert_eq!(out, b"\x1b[3J");
        assert!(!filter.has_buffered());
    }

    #[test]
    fn flush_emits_dangling_partial_sequence_at_eof() {
        let mut filter = ScrollbackClearFilter::default();
        let mut out = Vec::new();
        filter.filter(true, b"abc\x1b[3", &mut out);
        assert_eq!(out, b"abc");
        filter.flush(&mut out);
        assert_eq!(out, b"abc\x1b[3");
    }
}
