//! 文言の翻訳 (画面側の src/i18n.ts と同じ仕組み・同じ辞書)。
//! 日本語の文言そのものをキーにして、辞書 (src/locales/*.json、ビルド時に組み込む) から引く。
//! 簡体字の訳が無ければ英語を使い、英語の訳も無ければ日本語のまま返す。
//!
//! - 値の埋め込み: `t!("{n} 曲を更新しました", n = count)`
//! - 英語の単数 / 複数: 訳を "{n} song|{n} songs" のように | で分けると、n が 1 なら前、それ以外は後
//! - 言語は画面が起動時に `set_lang` で伝える (設定 / OS の言語)

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

const EN_JSON: &str = include_str!("../../../src/locales/en.json");
const ZH_CN_JSON: &str = include_str!("../../../src/locales/zh-CN.json");

/// 0 = 日本語, 1 = 英語, 2 = 中国語 (簡体字)
static LANG: AtomicU8 = AtomicU8::new(0);

fn en() -> &'static HashMap<String, String> {
    static EN: OnceLock<HashMap<String, String>> = OnceLock::new();
    EN.get_or_init(|| serde_json::from_str(EN_JSON).unwrap_or_default())
}

fn zh_cn() -> &'static HashMap<String, String> {
    static ZH_CN: OnceLock<HashMap<String, String>> = OnceLock::new();
    ZH_CN.get_or_init(|| serde_json::from_str(ZH_CN_JSON).unwrap_or_default())
}

pub fn set_lang(code: &str) {
    let selected = match code {
        "ja" => 0,
        "zh-CN" => 2,
        _ => 1,
    };
    LANG.store(selected, Ordering::Relaxed);
}

pub fn lang() -> &'static str {
    match LANG.load(Ordering::Relaxed) {
        0 => "ja",
        2 => "zh-CN",
        _ => "en",
    }
}

/// 簡体字の未訳も含め、英語の辞書から引いたときだけ単数 / 複数を選ぶ。
fn lookup<'a>(key: &'a str, vars: &[(&str, String)], zh: Option<&'a HashMap<String, String>>) -> &'a str {
    if let Some(text) = zh.and_then(|dict| dict.get(key)) {
        return text;
    }
    let Some(text) = en().get(key) else { return key };
    if let Some((one, many)) = text.split_once('|') {
        let n = vars
            .iter()
            .find(|(k, _)| *k == "n")
            .and_then(|(_, v)| v.replace([',', ' '], "").parse::<f64>().ok());
        if let Some(n) = n {
            return if n == 1.0 { one } else { many };
        }
    }
    text
}

pub fn tr(key: &str) -> String {
    tr_vars(key, &[])
}

/// 値を埋め込む。vars は (名前, 値)。n があれば単数 / 複数を選ぶ
pub fn tr_vars(key: &str, vars: &[(&str, String)]) -> String {
    let mut s = match lang() {
        "ja" => key,
        "zh-CN" => lookup(key, vars, Some(zh_cn())),
        _ => lookup(key, vars, None),
    }
    .to_string();
    for (k, v) in vars {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

/// `t!("文言")` / `t!("{n} 曲", n = x)`
#[macro_export]
macro_rules! t {
    ($key:literal) => {
        $crate::i18n::tr($key)
    };
    ($key:literal, $($name:ident = $val:expr),+ $(,)?) => {
        $crate::i18n::tr_vars($key, &[$((stringify!($name), ($val).to_string())),+])
    };
}

#[cfg(test)]
mod tests {
    #[test]
    fn missing_chinese_uses_english_plurals() {
        let empty = std::collections::HashMap::new();
        assert_eq!(super::lookup("設定", &[], Some(&empty)), "Settings");
        assert_eq!(super::lookup("{n} 曲", &[("n", "1".into())], Some(&empty)), "{n} song");
        assert_eq!(super::lookup("{n} 曲", &[("n", "1,234".into())], Some(&empty)), "{n} songs");
    }

    #[test]
    fn plural_and_vars() {
        super::set_lang("en");
        assert_eq!(crate::t!("{n} 曲", n = 1), "1 song");
        assert_eq!(crate::t!("{n} 曲", n = "1,234"), "1,234 songs");
        assert_eq!(crate::t!("辞書に無い文言"), "辞書に無い文言");
        super::set_lang("zh-CN");
        assert_eq!(super::lang(), "zh-CN");
        assert_eq!(crate::t!("設定"), "设置");
        assert_eq!(crate::t!("{n} 曲", n = 1), "1 首歌曲");
        assert_eq!(crate::t!("{n} 曲", n = "1,234"), "1,234 首歌曲");
        assert_eq!(crate::t!("辞書に無い文言"), "辞書に無い文言");
        super::set_lang("ja");
        assert_eq!(crate::t!("{n} 曲", n = 3), "3 曲");
    }
}
