//! The language of the app, and the texts that are shown outside the window: tray icon and notifications.
//! Messages for the window stay English here; `tm` in src/i18n.js translates them.
use std::collections::HashMap;
use std::sync::{PoisonError, RwLock};

/// The code, and the English name for Claude.
const LANGUAGES: [(&str, &str, &str); 20] = [
    ("en", "English", "{}"),
    ("ar", "Arabic", include_str!("../../src/languages/ar.json")),
    ("bn", "Bengali", include_str!("../../src/languages/bn.json")),
    ("de", "German", include_str!("../../src/languages/de.json")),
    ("es", "Spanish", include_str!("../../src/languages/es.json")),
    ("fa", "Persian", include_str!("../../src/languages/fa.json")),
    ("fr", "French", include_str!("../../src/languages/fr.json")),
    ("hi", "Hindi", include_str!("../../src/languages/hi.json")),
    ("id", "Indonesian", include_str!("../../src/languages/id.json")),
    ("it", "Italian", include_str!("../../src/languages/it.json")),
    ("ja", "Japanese", include_str!("../../src/languages/ja.json")),
    ("nl", "Dutch", include_str!("../../src/languages/nl.json")),
    ("pl", "Polish", include_str!("../../src/languages/pl.json")),
    ("pt", "Portuguese", include_str!("../../src/languages/pt.json")),
    ("ru", "Russian", include_str!("../../src/languages/ru.json")),
    ("sv", "Swedish", include_str!("../../src/languages/sv.json")),
    ("uk", "Ukrainian", include_str!("../../src/languages/uk.json")),
    ("ur", "Urdu", include_str!("../../src/languages/ur.json")),
    ("vi", "Vietnamese", include_str!("../../src/languages/vi.json")),
    ("zh", "Chinese", include_str!("../../src/languages/zh.json")),
];
const POINT: [&str; 7] = ["en", "bn", "hi", "ja", "ur", "zh", "ar"];

struct Now {
    code: &'static str,
    name: &'static str,
    words: HashMap<String, String>,
}
static NOW: RwLock<Option<Now>> = RwLock::new(None);

pub fn known(code: &str) -> bool {
    LANGUAGES.iter().any(|l| l.0 == code)
}

/// None: the language of the computer, or else English.
pub fn choose(code: Option<&str>) {
    let system = sys_locale::get_locale().unwrap_or_default().to_lowercase();
    let wanted = code.unwrap_or_else(|| system.split(['-', '_']).next().unwrap_or_default());
    let (code, name, words) = LANGUAGES.iter().find(|l| l.0 == wanted).unwrap_or(&LANGUAGES[0]);
    let words = serde_json::from_str(words).unwrap_or_default();
    *NOW.write().unwrap_or_else(PoisonError::into_inner) = Some(Now { code, name, words });
}

fn now<T>(get: impl FnOnce(&Now) -> T, otherwise: T) -> T {
    NOW.read().unwrap_or_else(PoisonError::into_inner).as_ref().map_or(otherwise, get)
}

pub fn code() -> &'static str {
    now(|n| n.code, "en")
}

pub fn name() -> &'static str {
    now(|n| n.name, "English")
}

/// Translates a text; `{0}` and so on become the values.
pub fn t(text: &str, values: &[&str]) -> String {
    let mut result = now(|n| n.words.get(text).cloned(), None).unwrap_or_else(|| text.into());
    for (i, value) in values.iter().enumerate() {
        result = result.replace(&format!("{{{i}}}"), value);
    }
    result
}

/// A size as people write it.
pub fn number(value: f64, digits: usize) -> String {
    let text = format!("{value:.digits$}");
    if POINT.contains(&code()) {
        text
    } else {
        text.replace('.', ",")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test, because the language is the same for the whole program.
    #[test]
    fn translates() {
        for (code, _, words) in LANGUAGES {
            assert!(serde_json::from_str::<HashMap<String, String>>(words).is_ok(), "{code}");
        }
        assert_eq!(t("{0} has only {1} GB free.", &["C:", &number(1.5, 1)]), "C: has only 1.5 GB free.");
        choose(Some("nl"));
        assert_eq!((code(), name()), ("nl", "Dutch"));
        assert_eq!(t("Exit", &[]), "Afsluiten");
        assert_eq!(number(1.5, 1), "1,5");
        choose(Some("xx"));
        assert_eq!(code(), "en");
    }
}
