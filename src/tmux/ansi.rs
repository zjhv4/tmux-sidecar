/// Clean terminal output by stripping ANSI/VT escape sequences and normalizing
/// carriage-return overwrites (e.g. progress bars).
pub fn clean_terminal_text(input: &str) -> String {
    let stripped = strip_ansi_sequences(input);
    normalize_carriage_returns(&stripped)
}

/// Strip ANSI CSI, OSC, DCS/PM/APC/SOS, and 2-byte ESC sequences.
pub fn strip_ansi_sequences(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        if bytes[i] == 0x1B {
            if i + 1 >= len {
                break;
            }
            match bytes[i + 1] {
                // CSI: ESC [ ... final byte 0x40..=0x7E
                b'[' => {
                    i += 2;
                    while i < len && !(0x40..=0x7E).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < len {
                        i += 1;
                    }
                }
                // OSC: ESC ] ... BEL (0x07) or ST (ESC \)
                b']' => {
                    i += 2;
                    while i < len {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1B && i + 1 < len && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                // DCS (P), SOS (X), PM (^), APC (_): terminated by ST (ESC \)
                b'P' | b'X' | b'^' | b'_' => {
                    i += 2;
                    while i < len {
                        if bytes[i] == 0x1B && i + 1 < len && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                // Character set designation: ESC ( X, ESC ) X, ESC * X, ESC + X
                b'(' | b')' | b'*' | b'+' => {
                    i = (i + 3).min(len);
                }
                // Other 2-byte ESC sequences
                _ => {
                    i += 2;
                }
            }
            continue;
        }

        // Skip BEL and NUL control characters
        if bytes[i] == 0x07 || bytes[i] == 0x00 {
            i += 1;
            continue;
        }

        // Copy valid UTF-8 scalar cleanly
        let rest = &input[i..];
        if let Some(ch) = rest.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    out
}

/// Normalize CRLF to LF and collapse standalone CR progress-bar overwrites on each line.
pub fn normalize_carriage_returns(input: &str) -> String {
    let normalized = input.replace("\r\n", "\n");
    let mut result = String::with_capacity(normalized.len());

    for (idx, line) in normalized.split('\n').enumerate() {
        if idx > 0 {
            result.push('\n');
        }
        if line.contains('\r') {
            // Keep the last non-empty CR segment (emulating progress-bar overwrite).
            let resolved = line.rsplit('\r').find(|seg| !seg.is_empty()).unwrap_or("");
            result.push_str(resolved);
        } else {
            result.push_str(line);
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_csi_colors_and_cursor_codes() {
        let raw = "\x1b[32mOK\x1b[0m \x1b[1;31mFAIL\x1b[m\x1b[2K";
        assert_eq!(clean_terminal_text(raw), "OK FAIL");
    }

    #[test]
    fn strips_osc_titles_and_shell_integration() {
        let raw = "\x1b]0;user@host:~\x07hello\x1b]133;A\x1b\\ world";
        assert_eq!(clean_terminal_text(raw), "hello world");
    }

    #[test]
    fn collapses_carriage_return_progress_bars() {
        let raw = "Downloading 10%\rDownloading 50%\rDownloading 100%\r\nDone";
        assert_eq!(clean_terminal_text(raw), "Downloading 100%\nDone");
    }

    #[test]
    fn preserves_utf8_characters() {
        let raw = "\x1b[36m中文输出 🚀\x1b[0m\n第二行";
        assert_eq!(clean_terminal_text(raw), "中文输出 🚀\n第二行");
    }
}
