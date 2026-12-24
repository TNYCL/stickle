use crate::{Note, rich};

/// True when the note has every word of the query, ignoring case and accents.
pub fn matches(note: &Note, query: &str) -> bool {
    let body = fold(&rich::plain(&note.body));
    fold(query)
        .split_whitespace()
        .all(|word| body.contains(word))
}

/// Lowercases and drops accents, so that "cozum" finds "Çözüm" and "isik"
/// finds "IŞIK" whatever the locale.
fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .map(|c| match c {
            'ı' | 'ì' | 'í' | 'î' | 'ï' => 'i',
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ğ' => 'g',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ş' => 's',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Color, NoteId};
    use jiff::Timestamp;

    #[test]
    fn finds_turkish_text_however_it_is_typed() {
        let mut note = Note::new(
            NoteId::new("n").unwrap(),
            Color::Yellow,
            Timestamp::UNIX_EPOCH,
        );
        note.body = "Çözüm: **IŞIK** aç, İstanbul".into();
        for query in [
            "cozum",
            "ÇÖZÜM",
            "ışık",
            "isik",
            "istanbul",
            "İSTANBUL",
            "aç çözüm",
            "ışık aç",
            "",
        ] {
            assert!(matches(&note, query), "{query}");
        }
        assert!(!matches(&note, "cozum ankara"));
    }
}
