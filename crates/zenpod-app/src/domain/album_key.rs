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

/// 曲の版 (リリース) を見分けるためのフォルダ。曲のフォルダの名前に「CD1」「Disc 2」「(Disc 1)」「[CD 2]」「CD 1 of 2」のような
/// 枚の印があれば取り除き、同じ版の別の枚のフォルダが同じ値になるようにする (印だけのフォルダならその上のフォルダ)。
/// 比べるためだけの値で、実際のフォルダとは限らない。画面の PC の曲のアルバム表示 (track-order.ts の releaseDir) と同じ見分け方
pub fn release_dir(path: &std::path::Path) -> std::path::PathBuf {
    let Some(dir) = path.parent() else { return std::path::PathBuf::new() };
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match (strip_disc(&name), dir.parent()) {
        (None, _) | (Some(_), None) => dir.to_path_buf(),
        (Some(rest), Some(up)) if rest.is_empty() => {
            if up.parent().is_some() { up.to_path_buf() } else { dir.to_path_buf() }
        }
        (Some(rest), Some(up)) => up.join(rest),
    }
}

/// フォルダの名前から枚の印を取り除いた残り (小文字・空白 1 つにそろえる)。印が無ければ None。
/// 印は、単語の頭の cd / disc / disk / ディスク + 区切り (空白・- _ . #) + 数字 (+「of 数字」) で、その後が単語の続きでないもの
fn strip_disc(name: &str) -> Option<String> {
    let c: Vec<char> = name.to_lowercase().chars().collect();
    let word = |i: usize| c.get(i).is_some_and(|ch| ch.is_alphanumeric());
    let skip = |mut j: usize, set: &[char]| {
        while j < c.len() && set.contains(&c[j]) {
            j += 1;
        }
        j
    };
    let digits = |j: usize| {
        let mut k = j;
        while k < c.len() && c[k].is_ascii_digit() {
            k += 1;
        }
        k
    };
    let mut keep = vec![true; c.len()];
    let mut found = false;
    let mut i = 0;
    while i < c.len() {
        let prefix = (i == 0 || !word(i - 1))
            .then(|| ["disc", "disk", "cd", "ディスク"].into_iter().find(|p| c[i..].starts_with(&p.chars().collect::<Vec<_>>())))
            .flatten();
        let Some(prefix) = prefix else {
            i += 1;
            continue;
        };
        let num = skip(i + prefix.chars().count(), &[' ', '-', '_', '.', '#']);
        let mut end = digits(num);
        if end == num || word(end) {
            // 数字が無い (「CDs」)・単語が続く (「CD1x」) なら印ではない
            i += 1;
            continue;
        }
        // 「of 2」も印のうち
        let of = skip(end, &[' ']);
        if c[of..].starts_with(&['o', 'f']) {
            let n = skip(of + 2, &[' ']);
            let e = digits(n);
            if e > n && !word(e) {
                end = e;
            }
        }
        keep[i..end].iter_mut().for_each(|k| *k = false);
        found = true;
        i = end;
    }
    found.then(|| {
        let rest: String = c.iter().zip(&keep).filter(|(_, k)| **k).map(|(ch, _)| if ch.is_alphanumeric() { *ch } else { ' ' }).collect();
        rest.split_whitespace().collect::<Vec<_>>().join(" ")
    })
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

    #[test]
    fn release_dirs() {
        use std::path::Path;
        let same = |a: &str, b: &str| assert_eq!(release_dir(Path::new(a)), release_dir(Path::new(b)), "{a} / {b}");
        let differ = |a: &str, b: &str| assert_ne!(release_dir(Path::new(a)), release_dir(Path::new(b)), "{a} / {b}");
        assert_eq!(release_dir(Path::new("/m/19 (Deluxe)/CD1/01.flac")), Path::new("/m/19 (Deluxe)"));
        assert_eq!(release_dir(Path::new("/m/19 (Deluxe)/ディスク 1/01.flac")), Path::new("/m/19 (Deluxe)"));
        assert_eq!(release_dir(Path::new("/m/19/01.flac")), Path::new("/m/19"));
        same("/m/A/CD1/01.flac", "/m/A/CD2/01.flac");
        same("/m/A/Disc 1/01.flac", "/m/A/disc-2/01.flac");
        same("/m/A/CD 1 of 2/01.flac", "/m/A/CD 2 of 2/01.flac");
        same("/m/Album (Disc 1)/01.flac", "/m/Album (Disc 2)/01.flac");
        same("/m/Album [CD 1]/01.flac", "/m/Album [CD2]/01.flac");
        same("/m/Album - Disc 1/01.flac", "/m/Album - Disc 2/01.flac");
        differ("/m/Album (Disc 1)/01.flac", "/m/Other (Disc 1)/01.flac");
        differ("/m/19/01.flac", "/m/19 (Deluxe)/CD1/01.flac");
        // 印ではないもの
        assert_eq!(release_dir(Path::new("/m/CD Collection/01.flac")), Path::new("/m/CD Collection"));
        assert_eq!(release_dir(Path::new("/m/CDs/01.flac")), Path::new("/m/CDs"));
        assert_eq!(release_dir(Path::new("/m/ABCD 1/01.flac")), Path::new("/m/ABCD 1"));
        assert_eq!(release_dir(Path::new("/m/CD/01.flac")), Path::new("/m/CD"));
    }
}
