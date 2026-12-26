//! Only translate explicit UI labels. User content never goes through the catalog.
use serde::{Deserialize, Serialize};
use std::cell::Cell;

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Language {
    En,
    #[default]
    Ru,
    De,
    Pt,
    Zh,
}

impl Language {
    pub(crate) const ALL: [Self; 5] = [Self::En, Self::Ru, Self::De, Self::Pt, Self::Zh];

    pub(crate) fn label(self) -> &'static str {
        [
            "English",
            "Русский",
            "Deutsch",
            "Português do Brasil",
            "简体中文",
        ][self as usize]
    }

    pub(crate) fn activate(self) {
        CURRENT.set(self);
    }
}

// The UI runs on one thread. Keep tests and background jobs independent.
thread_local! { static CURRENT: Cell<Language> = const { Cell::new(Language::Ru) }; }
static LABELS: &[(&str, [&str; 5])] = include!(concat!(env!("OUT_DIR"), "/catalog.rs"));

pub(crate) fn t(key: &str) -> &'static str {
    match LABELS.binary_search_by_key(&key, |(k, _)| *k) {
        Ok(i) => LABELS[i].1[CURRENT.get() as usize],
        Err(_) => {
            debug_assert!(false, "missing translation key {key}");
            ""
        }
    }
}

pub(crate) fn is_russian() -> bool {
    CURRENT.get() == Language::Ru
}

pub(crate) fn count(key: &str, value: usize) -> String {
    let form = match CURRENT.get() {
        Language::Ru if value % 10 == 1 && value % 100 != 11 => "one",
        Language::Ru if (2..=4).contains(&(value % 10)) && !(12..=14).contains(&(value % 100)) => {
            "few"
        }
        Language::Ru => "many",
        Language::Zh => "other",
        Language::Pt if value == 0 => "one",
        _ if value == 1 => "one",
        _ => "other",
    };
    t(&format!("{key}_{form}")).replace("{{count}}", &value.to_string())
}

#[test]
fn shared_search_translations_follow_language_and_plural_rules() {
    for language in Language::ALL {
        language.activate();
        assert!(!t("search.input.placeholder").is_empty());
        for n in [0, 1, 2, 11, 14, 21] {
            assert!(count("search.results.count", n).contains(&n.to_string()));
        }
    }
    Language::Ru.activate();
    for (n, result) in [
        (1, "1 результат"),
        (12, "12 результатов"),
        (23, "23 результата"),
    ] {
        assert_eq!(count("search.results.count", n), result);
    }
}
