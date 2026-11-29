//! 重複をアルバム単位で判断するときの、アルバムの見分け方 (配布リポジトリの Issue #30)。
//! アルバム名とアルバムアーティスト (無ければアーティスト) が同じなら同じアルバム。大文字・小文字と前後・連続の空白は区別しない

/// アルバムの鍵。アルバム名が無い曲は None (アルバム単位では扱わず、今までどおり曲ごとに判断する)
pub fn album_key(album: &str, album_artist: &str, artist: &str) -> Option<String> {
    let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let album = norm(album);
    if album.is_empty() {
        return None;
    }
    let who = if album_artist.trim().is_empty() { artist } else { album_artist };
    Some(format!("{album}\u{0}{}", norm(who)))
}

/// 一覧に出すアルバムの名前 ("アルバム — アーティスト")
pub fn album_label(album: &str, album_artist: &str, artist: &str) -> String {
    let who = if album_artist.trim().is_empty() { artist } else { album_artist };
    if who.trim().is_empty() { album.trim().to_string() } else { format!("{} — {}", album.trim(), who.trim()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(album_key("19", "Adele", "Adele"), album_key(" 19 ", "", "ADELE"));
        assert_eq!(album_key("Live  at  Home", "A", "x"), album_key("live at home", "a", "y"));
        assert_ne!(album_key("Greatest Hits", "", "A"), album_key("Greatest Hits", "", "B"));
        assert_eq!(album_key("", "A", "A"), None);
        assert_eq!(album_label("19", "", "Adele"), "19 — Adele");
        assert_eq!(album_label("19", "", ""), "19");
    }
}
