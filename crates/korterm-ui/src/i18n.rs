//! Small built-in English/Russian catalogue support.
//!
//! The selected language is process-wide and is fixed when the application starts. Preferences
//! stores the choice for the next launch; this avoids partially retranslating live terminal
//! windows and dialogs that may contain unsaved input.

use std::sync::atomic::{AtomicU8, Ordering};

use crate::settings::LanguagePreference;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English = 0,
    Russian = 1,
}

static LANGUAGE: AtomicU8 = AtomicU8::new(Language::English as u8);

pub fn initialize(preference: LanguagePreference) {
    let language = match preference {
        LanguagePreference::System => system_language(),
        LanguagePreference::English => Language::English,
        LanguagePreference::Russian => Language::Russian,
    };
    LANGUAGE.store(language as u8, Ordering::Relaxed);
}

pub fn language() -> Language {
    match LANGUAGE.load(Ordering::Relaxed) {
        1 => Language::Russian,
        _ => Language::English,
    }
}

pub fn is_russian() -> bool {
    language() == Language::Russian
}

/// Returns one of the two complete built-in translations.
pub fn text<'a>(english: &'a str, russian: &'a str) -> &'a str {
    if is_russian() {
        russian
    } else {
        english
    }
}

/// Selects the Russian singular/few/many form (1, 2–4, everything else; 11–14 are many).
pub fn russian_plural<'a>(count: usize, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let last_two = count % 100;
    if (11..=14).contains(&last_two) {
        many
    } else {
        match count % 10 {
            1 => one,
            2..=4 => few,
            _ => many,
        }
    }
}

fn system_language() -> Language {
    language_from_names(
        gtk4::glib::language_names()
            .iter()
            .map(|name| name.as_str()),
    )
}

fn language_from_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Language {
    for name in names {
        let code = name
            .split(['.', '@'])
            .next()
            .unwrap_or(name)
            .split(['_', '-'])
            .next()
            .unwrap_or(name)
            .to_ascii_lowercase();
        match code.as_str() {
            "ru" => return Language::Russian,
            "en" | "c" | "posix" => return Language::English,
            _ => {}
        }
    }
    Language::English
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn russian_locale_variants_choose_russian() {
        for locale in ["ru", "ru_RU", "ru-RU.UTF-8", "ru_RU.UTF-8@variant"] {
            assert_eq!(language_from_names([locale]), Language::Russian);
        }
    }

    #[test]
    fn unsupported_and_c_locales_fall_back_to_english() {
        assert_eq!(language_from_names(["de_DE.UTF-8"]), Language::English);
        assert_eq!(language_from_names(["C"]), Language::English);
        assert_eq!(language_from_names(std::iter::empty()), Language::English);
    }

    #[test]
    fn the_first_supported_language_wins() {
        assert_eq!(language_from_names(["de", "ru", "en"]), Language::Russian);
        assert_eq!(language_from_names(["en", "ru"]), Language::English);
    }

    #[test]
    fn russian_plural_uses_one_few_and_many_forms() {
        for count in [1, 21, 101] {
            assert_eq!(russian_plural(count, "one", "few", "many"), "one");
        }
        for count in [2, 3, 4, 22, 104] {
            assert_eq!(russian_plural(count, "one", "few", "many"), "few");
        }
        for count in [0, 5, 11, 12, 14, 20, 111] {
            assert_eq!(russian_plural(count, "one", "few", "many"), "many");
        }
    }
}
