//! 転送時の「アルバムアーティストをアーティストに変換する」処理。
//!
//! アルバムアーティストのタグがあればアーティストに移し、元のアーティストは曲名の `(feat. ...)` に残す。
//! 元のアーティストや曲名の feat の表記ゆれ (区切り・各国語の feat の印・括弧) をまとめて扱う。
//! コンピレーションの曲は、アルバムアーティストが「Various Artists」などのまとめ役の名前になるので変換しない。

use std::path::Path;

use super::{MediaInfo, write_tags};
use crate::domain::track::TagEdit;
use crate::error::Result;

/// `convert_album_artist` の結果
#[derive(Debug, Clone, Copy, Default)]
pub struct AlbumArtistConversion {
    /// アルバムアーティストがあったので、アーティストに移した
    pub converted: bool,
    /// 元のアーティストを曲名の (feat. ...) に移した
    pub title_changed: bool,
}

/// 転送時の設定「アルバムアーティストをアーティストに変換する」。アルバムアーティストのタグがあれば、
/// その値をアーティストのタグにして、アルバムアーティストは消す (iPod OS は機種によってアルバムアーティストを
/// アーティストとして表示できないため)。
///
/// 元のアーティストがアルバムアーティストと違う場合は、失われるアーティスト名を曲名の末尾に
/// ` (feat. ...)` として残す。元のアーティストの区切り (カンマ・セミコロン・&・スラッシュ・feat./ft./avec など) は
/// よく使われる形をまとめて扱う。アルバムアーティストの名前が一覧の先頭・真ん中・末尾のどこにあっても、
/// 1 つの塊として取り除く。曲名に既に feat があればまとめて重複を除く。
/// アルバムアーティスト名に `&` が含まれていても、アルバムアーティスト全体を 1 つの名前として扱う。
/// コンピレーションの曲 (`compilation` の印がある曲) は、アルバムアーティストをアーティストにすると
/// 曲ごとのアーティストが「Various Artists」などに変わってしまうので、タグを変えない
pub fn convert_album_artist(info: &mut MediaInfo) -> AlbumArtistConversion {
    if info.compilation {
        return AlbumArtistConversion::default();
    }
    let Some(aa) = info.album_artist.take().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
        return AlbumArtistConversion::default();
    };
    let title = info.title.clone().unwrap_or_default();
    let title_changed = match converted_tags(&title, info.artist.as_deref().unwrap_or(""), &aa) {
        Some(c) if c.title != title => {
            info.title = Some(c.title);
            info.title_tagged = true;
            true
        }
        _ => false,
    };
    info.artist = Some(aa);
    // 読みもアルバムアーティストのものを移す (元のアーティストの読みは合わなくなる)
    info.sort_artist = info.sort_album_artist.take();
    AlbumArtistConversion { converted: true, title_changed }
}

/// 変換した後の曲名とアーティスト
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ConvertedTags {
    pub title: String,
    pub artist: String,
}

/// 変換すると曲名かアーティストが変わる曲の、変換した後の値 (変わらなければ None)。
/// 曲名が無い曲は曲名を付けない
pub fn converted_tags(title: &str, artist: &str, album_artist: &str) -> Option<ConvertedTags> {
    let aa = album_artist.trim();
    if aa.is_empty() || aa == artist {
        return None;
    }
    let parsed = parse_artist(artist, aa);
    let mut feats = Vec::new();
    for token in parsed.base.into_iter().chain(parsed.feat) {
        add_token_unique(&mut feats, token, Some(aa));
    }
    let title = if feats.is_empty() || title.trim().is_empty() { title.to_string() } else { merge_title_feats(title, feats) };
    Some(ConvertedTags { title, artist: aa.to_string() })
}

/// ファイルのタグを `convert_album_artist` の結果に合わせる (iPod に入れるコピーに書く)。
/// `info` は変換後の `MediaInfo`
pub fn write_album_artist_as_artist(path: &Path, info: &MediaInfo, title_changed: bool) -> Result<()> {
    write_tags(
        path,
        &TagEdit {
            title: title_changed.then(|| info.title.clone().unwrap_or_default()),
            artist: info.artist.clone(),
            album_artist: Some(String::new()),
            sort_artist: Some(info.sort_artist.clone().unwrap_or_default()),
            sort_album_artist: Some(String::new()),
            ..Default::default()
        },
    )
}

/// 曲名の末尾の feat を切り分ける: (feat を除いた曲名, feat のアーティストの一覧)。無ければ曲名はそのまま
fn parse_title_feat(title: &str) -> (String, Vec<String>) {
    let mut pos = 0;
    let mut first = true;
    let mut main = title.to_string();
    let mut chunks = Vec::new();
    while let Some((start, end)) = find_feat_marker(title, pos) {
        if first {
            main = clean_base(&title[..start]);
            first = false;
        } else {
            chunks.push(clean_feat_piece(&title[pos..start]));
        }
        pos = end;
    }
    if first {
        return (main, Vec::new());
    }
    chunks.push(clean_feat_piece(&title[pos..]));
    let feats = chunks.iter().flat_map(|c| split_separators(c)).collect();
    (main, feats)
}

/// アーティストのタグを、メインのアーティストと feat のアーティストに分ける。
/// `aa` はアルバムアーティスト (`&` などを含む場合も 1 つの名前として扱う)
fn parse_artist(artist: &str, aa: &str) -> ParsedArtist {
    // 元のアーティストに含まれるアルバムアーティストは、区切りとして分解せずに消す
    let rest = strip_album_artist(artist, aa);
    let mut base_chunks = Vec::new();
    let mut feat_chunks = Vec::new();
    let mut pos = 0;
    let mut first = true;
    while let Some((start, end)) = find_feat_marker(&rest, pos) {
        if first {
            base_chunks.push(clean_base(&rest[..start]));
            first = false;
        } else {
            feat_chunks.push(clean_feat_piece(&rest[pos..start]));
        }
        pos = end;
    }
    if first {
        base_chunks.push(rest);
    } else {
        feat_chunks.push(clean_feat_piece(&rest[pos..]));
    }
    let base: Vec<ArtistToken> = base_chunks.iter().flat_map(|c| split_separator_tokens(c)).collect();
    let mut feat: Vec<ArtistToken> = feat_chunks.iter().flat_map(|c| split_separator_tokens(c)).collect();
    if !base.is_empty()
        && let Some(first_feat) = feat.first_mut()
        && first_feat.sep_before.trim().is_empty()
    {
        first_feat.sep_before = ", ".to_string();
    }
    ParsedArtist { base, feat }
}

#[derive(Clone)]
struct ArtistToken {
    name: String,
    /// この名前の前の区切り (元の表記のまま。最初の名前は空)
    sep_before: String,
}

struct ParsedArtist {
    base: Vec<ArtistToken>,
    feat: Vec<ArtistToken>,
}

/// 曲名に feat を足す。既にある feat の区切り・括弧・大文字小文字は変えず、足りない名前だけを後ろに足す
fn merge_title_feats(title: &str, new_feats: Vec<ArtistToken>) -> String {
    let Some((_, marker_end)) = find_feat_marker(title, 0) else {
        return format!("{} (feat. {})", title, join_tokens(&new_feats));
    };
    let existing: Vec<String> = parse_title_feat(title).1.iter().map(|n| clean_name(n).to_lowercase()).collect();
    let mut additions: Vec<ArtistToken> = Vec::new();
    for token in new_feats {
        let key = token.name.to_lowercase();
        if existing.contains(&key) || additions.iter().any(|x| x.name.to_lowercase() == key) {
            continue;
        }
        add_token_unique(&mut additions, token, None);
    }
    if additions.is_empty() {
        return title.to_string();
    }
    // feat の後ろの閉じ括弧があればその手前、無ければ曲名の末尾に足す
    let mut insert = title.len();
    for (i, ch) in title[marker_end..].char_indices() {
        if matches!(ch, ')' | ']' | '）' | '］') {
            insert = marker_end + i;
            break;
        }
    }
    let prefix = title[..insert].trim_end();
    let suffix = &title[insert..];
    format!("{prefix}, {}{suffix}", join_tokens(&additions))
}

fn join_tokens(tokens: &[ArtistToken]) -> String {
    let mut out = String::new();
    for (i, token) in tokens.iter().enumerate() {
        if i > 0 {
            if token.sep_before.trim().is_empty() {
                out.push_str(", ");
            } else {
                out.push_str(&token.sep_before);
            }
        }
        out.push_str(&token.name);
    }
    out
}

/// `artist` の中の `aa` を、前後が区切り・feat の印・文字列の端のときだけ 1 つの名前として取り除く。
/// 例えば `aa` が `Simon & Garfunkel` のとき、`Simon & Garfunkel & Guest` からは
/// `Simon & Garfunkel` をまるごと取り除いて `Guest` を残す (`Simon` と `Garfunkel` に分けない)
fn strip_album_artist(artist: &str, aa: &str) -> String {
    let aa = aa.trim();
    if aa.is_empty() {
        return artist.to_string();
    }
    let mut out = String::with_capacity(artist.len());
    let mut i = 0;
    while i < artist.len() {
        if let Some(end) = match_album_artist(artist, i, aa) {
            // 「Guest with Album Artist」: 名前の直前の with なども一緒に消す
            if let Some(start) = trailing_weak_marker(&out) {
                out.truncate(start);
                i = end;
                continue;
            }
            // 「Album Artist with Guest」: 名前の直後の with などは区切りとみる
            let gap = artist[end..].len() - artist[end..].trim_start().len();
            if matches_any_marker(artist, end + gap, STRONG_FEAT_MARKERS).is_none()
                && let Some(after) = matches_any_marker(artist, end + gap, WEAK_FEAT_MARKERS)
            {
                pop_trailing_separator(&mut out);
                if !out.trim().is_empty() {
                    out.push(',');
                }
                i = after;
                continue;
            }
            // 前に区切りがあれば、そちらを 1 つ消して後ろの区切りを残す
            // (例: 「Guest One, Album Artist & Guest Two」→「Guest One & Guest Two」)
            let trimmed = out.trim_end();
            if ends_with_separator(trimmed) {
                pop_trailing_separator(&mut out);
                i = end;
                continue;
            }
            let mut next = end;
            // 前に区切りが無ければ、後ろの空白と区切りを消す
            while let Some(ch) = artist[next..].chars().next() {
                if ch.is_whitespace() {
                    next += ch.len_utf8();
                } else {
                    break;
                }
            }
            if let Some(ch) = artist[next..].chars().next()
                && is_separator(ch)
            {
                next += ch.len_utf8();
            } else if let Some(end) = skip_separator_word(artist, next) {
                next = end;
            }
            while let Some(ch) = artist[next..].chars().next() {
                if ch.is_whitespace() {
                    next += ch.len_utf8();
                } else {
                    break;
                }
            }
            i = next;
            continue;
        }
        let Some(ch) = artist[i..].chars().next() else { break };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn match_album_artist(s: &str, at: usize, aa: &str) -> Option<usize> {
    let end = at + aa.len();
    let same = |a: &str, b: &str| a.chars().flat_map(char::to_lowercase).eq(b.chars().flat_map(char::to_lowercase));
    if !same(s.get(at..end)?, aa) {
        return None;
    }
    let left = s[..at].trim_end();
    let left_ok = left.is_empty()
        || ends_with_separator(left)
        || ends_with_feat_marker(left)
        || left.ends_with('(')
        || left.ends_with('[');
    if !left_ok {
        return None;
    }
    let right = s[end..].trim_start();
    let right_ok = right.is_empty()
        || starts_with_separator(right)
        || starts_with_feat_marker(right)
        || right.starts_with(')')
        || right.starts_with(']');
    right_ok.then_some(end)
}

fn is_separator(c: char) -> bool {
    matches!(c, ',' | ';' | '&' | '/' | '×' | '|' | '、' | '，' | '；' | '＆' | '／' | '・' | '与' | '與')
}

/// 語で書く区切り (前後に空白があるときだけ区切りとして扱う)
const WORD_SEPARATORS: &[&str] = &["and", "und", "och", "og", "et", "y", "e"];

/// 言語を問わず使われる feat の印 (feat./ft./featuring、各国語の決まった言い回し)
const STRONG_FEAT_MARKERS: &[&str] = &[
    "en collaboration avec",
    "con la colaboración de",
    "con la colaboracion de",
    "con la participación de",
    "con la participacion de",
    "com a participação de",
    "com a participacao de",
    "com participação de",
    "com participacao de",
    "em parceria com",
    "im duett mit",
    "en duo avec",
    "en featuring",
    "de la mano de",
    "junto con",
    "junto a",
    "insieme a",
    "совместно с",
    "при участии",
    "с участием",
    "featuring",
    "feat.",
    "feat",
    "ft.",
    "ft",
    "フィーチャリング",
    "フューチャリング",
    "フィーチャー",
    "피처링",
    "피쳐링",
    "F/",
    "avec",
];

/// 短い前置詞など、名前や曲名の中では普通の単語にもなるもの (With Confidence・Com Truise など)。
/// 括弧の中と、アーティストのタグでアルバムアーティストの名前と隣り合うときだけ拾う
const WEAK_FEAT_MARKERS: &[&str] = &["with", "con", "com", "mit", "med", "met"];

fn word_separator_end(s: &str, at: usize) -> Option<usize> {
    if at == 0 || !s[..at].chars().next_back().is_some_and(char::is_whitespace) {
        return None;
    }
    for w in WORD_SEPARATORS {
        let end = at + w.len();
        if end > s.len() {
            continue;
        }
        let Some(slice) = s.get(at..end) else { continue };
        if slice.eq_ignore_ascii_case(w) && s[end..].chars().next().is_some_and(char::is_whitespace) {
            return Some(end);
        }
    }
    None
}

fn separator_end_at(s: &str, at: usize) -> Option<usize> {
    let ch = s[at..].chars().next()?;
    if is_separator(ch) {
        return Some(at + ch.len_utf8());
    }
    word_separator_end(s, at)
}

fn starts_with_separator(s: &str) -> bool {
    if s.chars().next().is_some_and(is_separator) {
        return true;
    }
    WORD_SEPARATORS.iter().any(|w| {
        let end = w.len();
        s.len() > end
            && s.get(..end).is_some_and(|t| t.eq_ignore_ascii_case(w))
            && s[end..].chars().next().is_some_and(char::is_whitespace)
    })
}

fn ends_with_separator(s: &str) -> bool {
    let t = s.trim_end();
    if t.chars().next_back().is_some_and(is_separator) {
        return true;
    }
    WORD_SEPARATORS.iter().any(|w| {
        let Some(start) = t.len().checked_sub(w.len()) else { return false };
        start > 0
            && t.get(start..).is_some_and(|x| x.eq_ignore_ascii_case(w))
            && t[..start].chars().next_back().is_some_and(char::is_whitespace)
    })
}

fn pop_trailing_separator(out: &mut String) -> bool {
    let trimmed_len = out.trim_end().len();
    if trimmed_len == 0 {
        return false;
    }
    let trimmed = &out[..trimmed_len];
    if let Some(ch) = trimmed.chars().next_back()
        && is_separator(ch)
    {
        let mut cut = trimmed_len - ch.len_utf8();
        while let Some(ch) = out[..cut].chars().next_back() {
            if ch.is_whitespace() {
                cut -= ch.len_utf8();
            } else {
                break;
            }
        }
        out.truncate(cut);
        return true;
    }
    for w in WORD_SEPARATORS {
        let Some(start) = trimmed.len().checked_sub(w.len()) else { continue };
        if start == 0 {
            continue;
        }
        if trimmed.get(start..).is_some_and(|x| x.eq_ignore_ascii_case(w))
            && trimmed[..start].chars().next_back().is_some_and(char::is_whitespace)
        {
            let mut cut = start;
            while let Some(ch) = out[..cut].chars().next_back() {
                if ch.is_whitespace() {
                    cut -= ch.len_utf8();
                } else {
                    break;
                }
            }
            out.truncate(cut);
            return true;
        }
    }
    false
}

fn skip_separator_word(s: &str, at: usize) -> Option<usize> {
    WORD_SEPARATORS.iter().find_map(|w| {
        let end = at + w.len();
        if end > s.len() {
            return None;
        }
        let slice = s.get(at..end)?;
        (slice.eq_ignore_ascii_case(w) && s[end..].chars().next().is_some_and(char::is_whitespace)).then_some(end)
    })
}

fn starts_ascii_alnum(m: &str) -> bool {
    m.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
}

fn marker_before_ok(s: &str, at: usize, m: &str) -> bool {
    if !starts_ascii_alnum(m) {
        return true;
    }
    at == 0 || !s[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric())
}

fn marker_after_ok(s: &str, end: usize, m: &str) -> bool {
    if !starts_ascii_alnum(m) || m.ends_with('.') || m.ends_with('/') {
        return true;
    }
    end >= s.len() || !s[end..].chars().next().is_some_and(|c| c.is_alphanumeric())
}

fn marker_at(s: &str, at: usize, m: &str) -> Option<usize> {
    let end = at + m.len();
    if end > s.len() {
        return None;
    }
    let slice = s.get(at..end)?;
    (slice.eq_ignore_ascii_case(m) && marker_before_ok(s, at, m) && marker_after_ok(s, end, m)).then_some(end)
}

fn matches_any_marker(s: &str, at: usize, markers: &[&str]) -> Option<usize> {
    markers.iter().find_map(|m| marker_at(s, at, m))
}

fn starts_with_feat_marker(s: &str) -> bool {
    matches_any_marker(s, 0, STRONG_FEAT_MARKERS).is_some() || matches_any_marker(s, 0, WEAK_FEAT_MARKERS).is_some()
}

fn ends_with_feat_marker(s: &str) -> bool {
    STRONG_FEAT_MARKERS.iter().chain(WEAK_FEAT_MARKERS.iter()).any(|m| {
        let Some(start) = s.len().checked_sub(m.len()) else { return false };
        s.get(start..).is_some_and(|x| x.eq_ignore_ascii_case(m)) && marker_before_ok(s, start, m)
    })
}

fn inside_brackets(s: &str, at: usize) -> bool {
    let mut depth = 0i32;
    for ch in s[..at].chars() {
        match ch {
            '(' | '[' | '（' | '［' => depth += 1,
            ')' | ']' | '）' | '］' => depth = (depth - 1).max(0),
            _ => {}
        }
    }
    depth > 0
}

fn find_feat_marker(s: &str, from: usize) -> Option<(usize, usize)> {
    let mut prev = None;
    for (i, c) in s.char_indices() {
        // 英字の印は単語の先頭だけ。記号で始まる印は無い
        let skip = i < from || (c.is_ascii() && (!c.is_ascii_alphanumeric() || prev.is_some_and(char::is_alphanumeric)));
        prev = Some(c);
        if skip {
            continue;
        }
        if let Some(end) = matches_any_marker(s, i, STRONG_FEAT_MARKERS) {
            return Some((i, end));
        }
        if let Some(end) = matches_any_marker(s, i, WEAK_FEAT_MARKERS)
            && inside_brackets(s, i)
        {
            return Some((i, end));
        }
    }
    None
}

/// `s` の終わりが with などの語なら、その始まり
fn trailing_weak_marker(s: &str) -> Option<usize> {
    let t = s.trim_end();
    WEAK_FEAT_MARKERS.iter().find_map(|m| {
        let start = t.len().checked_sub(m.len())?;
        (t.get(start..)?.eq_ignore_ascii_case(m) && marker_before_ok(t, start, m)).then_some(start)
    })
}

fn clean_base(s: &str) -> String {
    let mut t = s.trim();
    while let Some(rest) = t.strip_suffix(&['(', '[', '（', '［'][..]) {
        t = rest.trim_end();
    }
    t.to_string()
}

fn clean_feat_piece(s: &str) -> String {
    let mut t = s.trim();
    loop {
        let before = t;
        t = t.trim();
        if let Some(rest) = t.strip_suffix(&['(', '[', '（', '［', ')', ']', '）', '］'][..]) {
            t = rest;
        }
        if let Some(rest) = t.strip_prefix(&[')', ']', '）', '］'][..]) {
            t = rest;
        }
        if t == before {
            break;
        }
    }
    t.to_string()
}

fn split_separators(s: &str) -> Vec<String> {
    split_separator_tokens(s).into_iter().map(|t| t.name).collect()
}

/// 区切りで分けた名前と、その前の区切りの表記 (元の「&」「;」「, 」「 and 」などをそのまま残す)
fn split_separator_tokens(s: &str) -> Vec<ArtistToken> {
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < s.len() {
        if let Some(end) = separator_end_at(s, i) {
            push_span(s, start, i, &mut spans);
            i = end;
            start = i;
        } else {
            let Some(ch) = s[i..].chars().next() else { break };
            i += ch.len_utf8();
        }
    }
    push_span(s, start, s.len(), &mut spans);
    let mut out: Vec<ArtistToken> = Vec::new();
    let mut prev_end: Option<usize> = None;
    for (a, b) in spans {
        let name = clean_name(&s[a..b]);
        if name.is_empty() {
            continue;
        }
        let sep_before = prev_end.map(|pe| s[pe..a].to_string()).unwrap_or_default();
        prev_end = Some(b);
        out.push(ArtistToken { name, sep_before });
    }
    out
}
fn push_span(s: &str, start: usize, end: usize, out: &mut Vec<(usize, usize)>) {
    let raw = &s[start..end];
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let a = start + (raw.len() - raw.trim_start().len());
    out.push((a, a + trimmed.len()));
}

fn clean_name(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn add_token_unique(out: &mut Vec<ArtistToken>, token: ArtistToken, skip: Option<&str>) {
    let name = clean_name(&token.name);
    if name.is_empty() {
        return;
    }
    let key = name.to_lowercase();
    if skip.is_some_and(|s| clean_name(s).to_lowercase() == key) {
        return;
    }
    if out.iter().any(|x| x.name.to_lowercase() == key) {
        return;
    }
    let mut token = ArtistToken { name, sep_before: token.sep_before };
    if out.is_empty() {
        token.sep_before.clear();
    }
    out.push(token);
}
