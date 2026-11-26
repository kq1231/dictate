//! Transcript text cleaning.

/// Remove `<xx-XX>` language tags and ANSI escape sequences.
pub fn clean_text(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'<' => {
                if let Some(end_rel) = text[i + 1..].find('>') {
                    let inner = &text[i + 1..i + 1 + end_rel];
                    let is_tag = !inner.is_empty()
                        && inner.len() <= 8
                        && inner.chars().all(|c| c == '-' || c.is_ascii_alphabetic());
                    if is_tag {
                        i += end_rel + 2;
                        continue;
                    }
                }
                out.push('<');
                i += 1;
            }
            0x1b => i = skip_ansi(bytes, i),
            _ => {
                let ch = text[i..].chars().next().unwrap_or('\u{fffd}');
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}

/// CSI: ESC [ params(0x30-0x3F) intermediates(0x20-0x2F) final(0x40-0x7E)
fn skip_ansi(bytes: &[u8], i: usize) -> usize {
    let mut j = i + 1;
    if j < bytes.len() && bytes[j] == b'[' {
        j += 1;
        while j < bytes.len() && !(0x40..=0x7e).contains(&bytes[j]) {
            j += 1;
        }
        (j + 1).min(bytes.len())
    } else {
        j
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_ansi_and_tags() {
        assert_eq!(clean_text("\u{1b}[2mhi\u{1b}[0m"), "hi");
        assert_eq!(clean_text("<en-US>hi"), "hi");
        assert_eq!(clean_text("a<b"), "a<b");
    }
}
