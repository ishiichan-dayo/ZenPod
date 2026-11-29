//! 重複をアルバム単位で判断する転送 (設定の「判断の単位: アルバムごと」。配布リポジトリの Issue #30)。
//!
//! 同じアルバム名で中身の違う版 (1 枚組と 2 枚組など) を送ると、曲ごとの判断では一致した曲だけが飛ばされ (上書きされ)、
//! 残りが足されて、知らないうちにアルバムが混ざる。アルバム単位では、転送を始めたときに iPod にあったアルバムを
//! - スキップ: 1 曲も送らない (iPod のアルバムはそのまま)
//! - 上書き: 一致する曲は今までどおり上書きし (再生回数・評価・プレイリストはそのまま)、
//!   転送が終わったら、そのアルバムの今回書かなかった曲を、確認してから消す (選んだ版に入れ替わる)
//!
//! にする。同じ転送の中に同じアルバムの別の版 (別のフォルダ。`release_dir`) があるときは、先に出てきた版だけを送り、
//! 後の版は送らない (どちらの版にするか決められないので。スキップでも上書きでも)。
//! 「両方残す」はアルバム単位でも今までどおり。アルバム名の無い曲とポッドキャスト・オーディオブックは曲ごとに判断する。
//!
//! 消すのは確実なときだけにする: 送れなかった曲 (エラー) があるアルバム・別の版の曲を送らなかったアルバムは消さない。
//! 途中で止まった転送 (取り消し・切断・容量不足) では何も消さない (`transfer.rs`)。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use ipod_core::domain::audio::MediaKind;
use ipod_core::domain::track::TrackView;
use ipod_core::media;

use crate::domain::album_key::{album_key, album_label, release_dir};

/// 1 曲をどうするか
pub(super) enum Decision {
    /// 送る (アルバム単位で扱う曲なら、そのアルバムの鍵)
    Send(Option<String>),
    /// 送らない。`other_release` は同じ転送の中の別の版 (iPod には入っていない)、false は iPod にあるアルバム
    Skip { other_release: bool },
}

pub(super) struct Albums {
    replace: bool,
    /// 転送を始めたときに iPod にあったアルバム → (名前, 曲の ID)。音楽の曲だけ
    on_ipod: HashMap<String, (String, Vec<u64>)>,
    /// 今回の転送で出会った、iPod にあったアルバム (出会った順)
    met: Vec<String>,
    /// 書いた (足した・上書きした) 曲の ID
    written: HashSet<u64>,
    /// 今回の転送で、アルバムごとに先に出てきた版のフォルダ
    first_release: HashMap<String, PathBuf>,
    /// 同じ転送の中に別の版があったので、後の版を送らなかったアルバムの名前 (出会った順)
    other_release: Vec<String>,
    /// 消さないアルバム (送れなかった曲がある・別の版の曲を送らなかった)
    keep: HashSet<String>,
}

/// 確認してから消す、アルバムの今回書かなかった曲
pub(super) struct Leftover {
    pub name: String,
    pub ids: Vec<u64>,
}

impl Albums {
    /// `tracks` は転送を始めたときの iPod の曲
    pub(super) fn new(tracks: &[TrackView], replace: bool) -> Self {
        let mut on_ipod: HashMap<String, (String, Vec<u64>)> = HashMap::new();
        for t in tracks.iter().filter(|t| t.kind == MediaKind::Music) {
            let (Some(key), Ok(id)) = (album_key(&t.album, &t.album_artist, &t.artist), t.id.parse::<u64>()) else { continue };
            on_ipod.entry(key).or_insert_with(|| (album_label(&t.album, &t.album_artist, &t.artist), Vec::new())).1.push(id);
        }
        Albums {
            replace,
            on_ipod,
            met: Vec::new(),
            written: HashSet::new(),
            first_release: HashMap::new(),
            other_release: Vec::new(),
            keep: HashSet::new(),
        }
    }

    /// 曲を送る前に呼ぶ
    pub(super) fn decide(&mut self, src: &Path) -> Decision {
        let Ok(info) = media::read_info(src) else { return Decision::Send(None) };
        if media::detect_kind(src, &info) != MediaKind::Music {
            return Decision::Send(None);
        }
        let (album, album_artist, artist) =
            (info.album.as_deref().unwrap_or(""), info.album_artist.as_deref().unwrap_or(""), info.artist.as_deref().unwrap_or(""));
        let Some(key) = album_key(album, album_artist, artist) else { return Decision::Send(None) };
        // 同じ転送の中の別の版は送らない (先に出てきた版だけ)。そのアルバムは消さない
        let release = release_dir(src);
        match self.first_release.get(&key) {
            Some(first) if *first != release => {
                let label = album_label(album, album_artist, artist);
                if !self.other_release.contains(&label) {
                    self.other_release.push(label);
                }
                self.keep.insert(key);
                return Decision::Skip { other_release: true };
            }
            Some(_) => {}
            None => {
                self.first_release.insert(key.clone(), release);
            }
        }
        if !self.on_ipod.contains_key(&key) {
            return Decision::Send(Some(key));
        }
        if !self.met.contains(&key) {
            self.met.push(key.clone());
        }
        if self.replace { Decision::Send(Some(key)) } else { Decision::Skip { other_release: false } }
    }

    /// 書いた曲 (足した・上書きした) の ID
    pub(super) fn wrote(&mut self, id: u64) {
        self.written.insert(id);
    }

    /// 送れなかった曲のアルバム (その古い曲は消さない)
    pub(super) fn failed(&mut self, key: &str) {
        self.keep.insert(key.to_string());
    }

    /// 上書きのとき、iPod にあったアルバムのうち、今回書かなかった曲 (アルバムごと。確認してから消す)
    pub(super) fn leftovers(&self) -> Vec<Leftover> {
        if !self.replace {
            return Vec::new();
        }
        self.met
            .iter()
            .filter(|k| !self.keep.contains(*k))
            .filter_map(|k| self.on_ipod.get(k))
            .map(|(name, ids)| Leftover { name: name.clone(), ids: ids.iter().copied().filter(|id| !self.written.contains(id)).collect() })
            .filter(|l| !l.ids.is_empty())
            .collect()
    }

    /// 同じ転送の中に別の版があったので、後の版を送らなかったアルバムの名前
    pub(super) fn other_releases(&self) -> Vec<String> {
        self.other_release.clone()
    }

    /// iPod にあったアルバムの名前 (出会った順)
    pub(super) fn labels(&self) -> Vec<String> {
        self.met.iter().filter_map(|k| self.on_ipod.get(k)).map(|(label, _)| label.clone()).collect()
    }
}
