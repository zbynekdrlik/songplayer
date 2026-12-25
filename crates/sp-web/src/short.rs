//! A text of a page made to fit one message.

/// The start of `text` that takes at most `room` bytes in JSON, and whether
/// that is not all of it.
pub fn shorten(text: &str, room: usize) -> (&str, bool) {
    let mut taken = 0;
    for (at, c) in text.char_indices() {
        taken += match c {
            '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
            '\0'..='\u{1f}' => 6,
            c => c.len_utf8(),
        };
        if taken > room {
            return (&text[..at], true);
        }
    }
    (text, false)
}

#[cfg(test)]
mod tests {
    use super::shorten;

    #[test]
    fn a_text_is_cut_at_a_character_by_its_length_in_json() {
        // Every character of the first two pages, and longer ones.
        let mut all: Vec<char> = (0..512).filter_map(char::from_u32).collect();
        all.extend(['ľ', '€', '😀']);
        for c in all {
            let text = c.to_string();
            let json = serde_json::to_string(&text).unwrap().len() - 2;
            assert_eq!(shorten(&text, json), (text.as_str(), false), "{c:?}");
            assert_eq!(shorten(&text, json - 1), ("", true), "{c:?}");
        }
        assert_eq!(shorten("aľ\"b", 5), ("aľ\"", true));
        assert_eq!(shorten("aľ\"b", 6), ("aľ\"b", false));
        assert_eq!(shorten("", 0), ("", false));
    }
}
