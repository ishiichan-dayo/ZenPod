//! 画面が起動する前 (起動時の確認ダイアログなど) に使う言語

/// 画面が開く前も src/i18n.ts の detectLang と同じ規則で言語を選ぶ。
pub fn initial_lang(pref: Option<String>, os_locale: &str) -> String {
    if let Some(code @ ("ja" | "en" | "zh-CN")) = pref.as_deref() {
        return code.into();
    }
    let locale = os_locale.to_ascii_lowercase();
    let mut parts = locale.split(['-', '_']);
    match (parts.next(), parts.next()) {
        (Some("ja"), _) => "ja".into(),
        (Some("zh"), None | Some("hans" | "cn" | "sg" | "my")) => "zh-CN".into(),
        _ => "en".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pref_wins_then_os() {
        assert_eq!(initial_lang(Some("en".into()), "ja-JP"), "en");
        assert_eq!(initial_lang(None, "ja-JP"), "ja");
        assert_eq!(initial_lang(None, "JA"), "ja");
        assert_eq!(initial_lang(Some("zh-CN".into()), "en-US"), "zh-CN");
        assert_eq!(initial_lang(Some("zh-CN".into()), "zh-TW"), "zh-CN");
        assert_eq!(initial_lang(Some("ja".into()), "zh-Hans"), "ja");
        assert_eq!(initial_lang(Some("system".into()), "zh"), "zh-CN");
        assert_eq!(initial_lang(None, "fr-FR"), "en");
        assert_eq!(initial_lang(None, ""), "en");
    }

    #[test]
    fn system_uses_simplified_chinese_only_for_matching_locales() {
        for locale in ["zh-Hans-CN", "zh-Hans-HK", "ZH_CN", "zh-SG", "zh-MY"] {
            assert_eq!(initial_lang(None, locale), "zh-CN", "{locale}");
        }
        for locale in ["zh-TW", "zh-HK", "zh-MO", "zh-Hant", "ZH_HANT_CN", "zh-US"] {
            assert_eq!(initial_lang(None, locale), "en", "{locale}");
        }
    }
}
