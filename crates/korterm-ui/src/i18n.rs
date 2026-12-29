//! Small built-in English/Russian catalogue support backed by `kor_desktop::i18n`.

pub use kor_desktop::i18n::{is_russian, russian_plural, text};

use crate::settings::LanguagePreference;

pub fn initialize(preference: LanguagePreference) {
    let mapped = match preference {
        LanguagePreference::System => kor_desktop::i18n::LanguagePreference::System,
        LanguagePreference::English => kor_desktop::i18n::LanguagePreference::English,
        LanguagePreference::Russian => kor_desktop::i18n::LanguagePreference::Russian,
    };
    kor_desktop::i18n::initialize(mapped);
}
