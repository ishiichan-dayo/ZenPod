//! 重複をアルバム単位で判断する転送 (設定の「判断の単位: アルバムごと」。配布リポジトリの Issue #30)。
//!
//! 同じアルバム名で中身の違う版 (1 枚組と 2 枚組など) を送ると、曲ごとの判断では一致した曲だけが飛ばされ (上書きされ)、
//! 残りが足されて、知らないうちにアルバムが混ざる。アルバム単位では、転送を始めたときに iPod にあったアルバムを
//! - スキップ: 1 曲も送らない (iPod のアルバムはそのまま)
//! - 上書き: 一致する曲は今までどおり上書きし (再生回数・評価・プレイリストはそのまま)、
//!   最後に、そのアルバムの今回書かなかった曲を消す (選んだ版に入れ替わる)
//!
//! にする。「両方残す」はアルバム単位でも今までどおり。アルバム名の無い曲は曲ごとに判断する。

use std::collections::{HashMap, HashSet};
use std::path::Path;

use ipod_core::domain::track::TrackView;
use ipod_core::media;

use crate::domain::album_key::{album_key, album_label};

pub(super) struct Albums {
    replace: bool,
    /// 転送を始めたときに iPod にあったアルバム → (名前, 曲の ID)
    on_ipod: HashMap<String, (String, Vec<u64>)>,
    /// 今回の転送で出会った、iPod にあったアルバム (出会った順)
    met: Vec<String>,
    /// 書いた (足した・上書きした) 曲の ID
    written: HashSet<u64>,
}

impl Albums {
    /// `tracks` は転送を始めたときの iPod の曲
    pub(super) fn new(tracks: &[TrackView], replace: bool) -> Self {
        let mut on_ipod: HashMap<String, (String, Vec<u64>)> = HashMap::new();
        for t in tracks {
            let (Some(key), Ok(id)) = (album_key(&t.album, &t.album_artist, &t.artist), t.id.parse::<u64>()) else { continue };
            on_ipod.entry(key).or_insert_with(|| (album_label(&t.album, &t.album_artist, &t.artist), Vec::new())).1.push(id);
        }
        Albums { replace, on_ipod, met: Vec::new(), written: HashSet::new() }
    }

    /// 曲を送る前に呼ぶ。スキップのときに、この曲のアルバムが iPod にあれば送らない
    /// (Some。中身は、そのアルバムに初めて出会ったときだけ iPod にある曲の ID。プレイリストへの転送で足す)
    pub(super) fn skip(&mut self, src: &Path) -> Option<Vec<u64>> {
        let info = media::read_info(src).ok()?;
        let key = album_key(info.album.as_deref().unwrap_or(""), info.album_artist.as_deref().unwrap_or(""), info.artist.as_deref().unwrap_or(""))?;
        let (_, ids) = self.on_ipod.get(&key)?;
        let first = !self.met.contains(&key);
        if first {
            self.met.push(key);
        }
        if self.replace {
            return None;
        }
        Some(if first { ids.clone() } else { Vec::new() })
    }

    /// 書いた曲 (足した・上書きした) の ID
    pub(super) fn wrote(&mut self, id: u64) {
        self.written.insert(id);
    }

    /// 上書きのとき、iPod にあったアルバムのうち、今回書かなかった曲 (転送が終わったら消す)
    pub(super) fn leftovers(&self) -> Vec<u64> {
        if !self.replace {
            return Vec::new();
        }
        self.met
            .iter()
            .filter_map(|k| self.on_ipod.get(k))
            .flat_map(|(_, ids)| ids.iter().copied())
            .filter(|id| !self.written.contains(id))
            .collect()
    }

    /// iPod にあったアルバムの名前 (出会った順)
    pub(super) fn labels(&self) -> Vec<String> {
        self.met.iter().filter_map(|k| self.on_ipod.get(k)).map(|(label, _)| label.clone()).collect()
    }
}
