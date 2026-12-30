//! Where a line of text may end.

use unicode_segmentation::UnicodeSegmentation;

/// Splits text into the parts that stay together on a line: words with the blank or hyphen after
/// them, and single letters of scripts that have no blanks.
pub fn parts(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let mut chars = rest.char_indices().peekable();
        while let Some((at, char)) = chars.next() {
            let end = at + char.len_utf8();
            let next = chars.peek().map(|(_, char)| *char);
            if next.is_none_or(|next| may_end_between(char, next)) {
                let part;
                (part, rest) = rest.split_at(end);

                return Some(part);
            }
        }

        None
    })
}

fn may_end_between(before: char, after: char) -> bool {
    if matches!(
        before,
        ' ' | '-' | '\u{2013}' | '\u{2014}' | '\u{200B}' | '\u{3000}'
    ) {
        return true;
    }

    let opens = matches!(
        before,
        '「' | '『' | '（' | '【' | '〈' | '《' | '〔' | '［' | '｛'
    );
    // Marks, small letters and closing punctuation belong to the letter before them.
    let stays = matches!(after, '、' | '。' | '，' | '．' | '：' | '；' | '！' | '？' | '」' | '』' | '）' | '】'
        | '〉' | '》' | '〕' | '］' | '｝' | '々' | 'ー' | '・' | '…' | '‥' | '\u{3099}'..='\u{309E}' | '\u{30FD}'..='\u{30FE}'
        | 'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'っ' | 'ゃ' | 'ゅ' | 'ょ' | 'ゎ'
        | 'ァ' | 'ィ' | 'ゥ' | 'ェ' | 'ォ' | 'ッ' | 'ャ' | 'ュ' | 'ョ' | 'ヮ' | 'ヵ' | 'ヶ')
        || (after.is_ascii_punctuation() && !matches!(after, '(' | '[' | '{'))
        || matches!(after, ' ' | '\u{3000}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}');

    (is_ideograph(before) || is_ideograph(after)) && !opens && !stays && !matches!(before, '(' | '[' | '{')
}

/// Chinese and Japanese. Korean has blanks between its words.
fn is_ideograph(char: char) -> bool {
    matches!(char, '\u{2E80}'..='\u{312F}' | '\u{31A0}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}'
        | '\u{FF01}'..='\u{FF9F}' | '\u{20000}'..='\u{3FFFD}')
}

/// Cuts off what fits in a line, at least one letter, of a word that is wider than that. The caller
/// takes one part at a time and can stop, since a word can be as long as a whole document.
pub fn split_first(word: &str, room: f32, mut width: impl FnMut(&str) -> f32) -> (&str, &str) {
    let mut used = 0.0;
    for (at, letter) in word.grapheme_indices(true) {
        // Blanks at the end may stick out.
        let next = if letter == " " { 0.0 } else { width(letter) };
        if at > 0 && used + next > room {
            return word.split_at(at);
        }

        used += next;
    }

    (word, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_end_after_words_and_between_ideographs() {
        let split = |text| parts(text).collect::<Vec<_>>();
        assert_eq!(
            split("a well-known  word"),
            ["a ", "well-", "known ", " ", "word"]
        );
        assert_eq!(
            split("日本語、「東京」です。"),
            ["日", "本", "語、", "「東", "京」", "で", "す。"]
        );
        assert_eq!(split("see 日本 (x)"), ["see ", "日", "本 ", "(x)"]);
        assert_eq!(split("한국어 글"), ["한국어 ", "글"]);
        assert_eq!(split(""), [""; 0]);
    }

    #[test]
    fn a_long_word_is_split_between_letters() {
        let split = |word, room| {
            let mut rest = word;
            std::iter::from_fn(|| {
                let part;
                (part, rest) = split_first(rest, room, |_| 1.0);
                Some(part).filter(|part| !part.is_empty())
            })
            .collect::<Vec<_>>()
        };
        assert_eq!(split("abcdefg ", 3.0), ["abc", "def", "g "]);
        assert_eq!(split("abc ", 3.0), ["abc "]);
        // A letter with its accent, and an emoji of several characters.
        assert_eq!(split("e\u{301}👩‍💻x", 1.0), ["e\u{301}", "👩‍💻", "x"]);
        assert_eq!(split("ab", 0.0), ["a", "b"]);
    }
}
