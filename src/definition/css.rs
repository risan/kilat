//! CSS, SCSS and LESS.

use super::DefKind;
use super::parsed::Reader;
use crate::syntax::Kind;

pub fn parse(reader: &mut Reader) {
    let place = reader.whole_file();
    // Whether the statement so far can still be a selector.
    let mut selector = true;

    for index in 0..reader.len() {
        let Some(kind) = reader.kind(index) else {
            return;
        };
        let word = reader.word(index);
        let first = index == 0 || matches!(reader.sign(index - 1), b'{' | b'}' | b';');

        if first {
            selector = !word.starts_with('@') && kind != Kind::Property;
        }

        match kind {
            Kind::Variable if first && reader.is(index + 1, b':') => {
                reader.add(index, DefKind::Variable, &place);
            }
            Kind::Keyword if first && matches!(word, "@mixin" | "@function") => {
                reader.add(index + 1, DefKind::Function, &place);
            }
            Kind::Keyword if first && word == "@keyframes" => {
                reader.add(index + 1, DefKind::Selector, &place);
            }
            Kind::Attribute if selector && word.starts_with(['.', '#', '%']) => {
                reader.add(index, DefKind::Selector, &place);
            }
            // The steps of an animation look like elements.
            Kind::Tag
                if (first || selector && reader.is(index - 1, b',')) && !matches!(word, "from" | "to") =>
            {
                reader.add(index, DefKind::Selector, &place);
            }
            _ => {}
        }
    }
}
