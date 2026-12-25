//! A field of one line that is typed into. The next letter always goes to its end.

/// Adds typed or pasted text, up to `most` characters. Returns whether anything has
/// changed.
pub fn insert(field: &mut String, text: &str, most: usize) -> bool {
    let before = field.len();
    let room = most.saturating_sub(field.chars().count());
    // Only the first line. Control characters belong to shortcuts.
    let line = text.lines().next().unwrap_or_default();
    let line = if field.is_empty() {
        line.trim_start()
    } else {
        line
    };
    let typed = line.chars().filter(|c| !c.is_control());
    field.extend(typed.take(room));
    field.len() != before
}

/// The same for a text that can have several lines.
pub fn insert_lines(field: &mut String, text: &str, most: usize) -> bool {
    let before = field.len();
    let room = most.saturating_sub(field.chars().count());
    let text = if field.is_empty() {
        text.trim_start()
    } else {
        text
    };
    let is_kept = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
    field.extend(text.chars().filter(is_kept).take(room));
    field.len() != before
}

/// Deletes the last character, or the last word. Returns whether anything has changed.
pub fn delete(field: &mut String, whole_word: bool) -> bool {
    let before = field.len();
    if whole_word {
        let rest = field.trim_end();
        let end = rest.rfind(char::is_whitespace).map_or(0, |space| space + 1);
        field.truncate(end);
    } else {
        field.pop();
    }
    field.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_takes_one_line_and_no_more_than_it_can() {
        let mut field = String::new();
        assert!(insert(&mut field, "  api\u{8}\nmore", 9));
        assert_eq!(field, "api");
        assert!(!insert(&mut field, "\u{1b}\r", 9));
        assert!(insert(&mut field, " dan hati", 9));
        assert_eq!(field, "api dan h");
        assert!(!insert(&mut field, "x", 9), "it is full");
    }

    #[test]
    fn a_text_of_several_lines_keeps_them() {
        let mut field = String::new();
        assert!(insert_lines(&mut field, " \r\n one\r\n\ttwo\u{8}\n", 40));
        assert_eq!(field, "one\n\ttwo\n");
        assert!(insert_lines(&mut field, "  three", 40));
        assert_eq!(field, "one\n\ttwo\n  three");
        assert!(!insert_lines(&mut field, "\r\u{1b}", 40));
        assert!(insert_lines(&mut field, "123456", 18));
        assert_eq!(field, "one\n\ttwo\n  three12");
        assert!(!insert_lines(&mut field, "3", 18));
    }

    #[test]
    fn a_field_is_emptied_by_letters_or_by_words() {
        let mut field = "red  heart ".to_owned();
        assert!(delete(&mut field, false));
        assert_eq!(field, "red  heart");
        assert!(delete(&mut field, true));
        assert_eq!(field, "red  ");
        assert!(delete(&mut field, true));
        assert!(!delete(&mut field, true) && !delete(&mut field, false));
    }
}
