//! PC → iPod の転送と、iPod → PC の書き出し

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use ipod_core::domain::audio::{ConvertTarget, CustomFormat, CustomTarget, Format};
use ipod_core::domain::photo::PhotoOutcome;
use ipod_core::domain::track::{AddOptions, AddOutcome};
use ipod_core::domain::video::{VideoOptions, VideoPlacement, VideoSize};
use ipod_core::media::video::Progress;
use ipod_core::{media, t};
use serde::{Deserialize, Serialize};

use super::events::{AlbumRemoval, AlbumRemovalItem, AppEvent, TransferProgress, TransferSummary};
use super::ffmpeg::Ffmpeg;
use super::pc_artwork::PcArtwork;
use super::ports::EventSink;
use super::session::LibrarySession;
use super::transfer_ahead::Ahead;
use super::transfer_albums::{Albums, Decision, Leftover};
use crate::domain::export_name::{export_stem, unique_path};
use crate::domain::id::{parse_ids, parse_opt_id};
use crate::error::{AppError, AppResult};

/// 設定で作ったカスタムの変換先 (画面の設定 `customConverts` の 1 件)
#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CustomConvert {
    pub id: String,
    /// "aac" / "alac" / "mp3"
    pub format: String,
    /// ffmpeg の符号化のオプション (空白で区切る)
    #[serde(default)]
    pub args: String,
    /// 「いつも変換する」などで、これより高いビットレートの曲だけ変換する目安 (0 なら非可逆の曲は変換しない)
    #[serde(default)]
    pub kbps: u32,
}

impl CustomConvert {
    /// 変換先にする。形式やオプションが使えなければその理由
    pub fn target(&self) -> AppResult<ConvertTarget> {
        let format = CustomFormat::parse(&self.format).ok_or_else(|| AppError::msg(t!("カスタムの変換先の形式が分かりません")))?;
        CustomTarget::new(format, &self.args, self.kbps).map(ConvertTarget::Custom).map_err(AppError::msg)
    }
}

/// 転送の設定 (画面の設定から渡す)。変換先は "alac" / "aac:256" / "mp3:320" / "mp3vbr:0" / "custom:<id>"
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferOptions {
    pub skip_duplicates: bool,
    /// 同じ曲があれば置き換える (skip_duplicates より優先)
    #[serde(default)]
    pub replace_duplicates: bool,
    pub auto_reading: bool,
    pub artwork: bool,
    /// iPod に置くコピーの埋め込みのジャケットを縮める (`AddOptions::shrink_artwork`)
    #[serde(default)]
    pub shrink_artwork: bool,
    /// 縮める大きさ (長い辺の px)。無ければ既定
    #[serde(default)]
    pub artwork_size: Option<u32>,
    pub lossless_to: Option<String>,
    pub lossy_to: Option<String>,
    /// 「変換して転送」で選んだ形式 (無ければふだんどおり)
    #[serde(default)]
    pub convert_all_to: Option<String>,
    /// 重複をアルバム単位で判断する (`transfer_albums`。スキップ・上書きのときだけ)
    #[serde(default)]
    pub duplicates_by_album: bool,
    /// iPod OS で FLAC を変換せずに送る (`AddOptions::flac_as_is`)
    #[serde(default)]
    pub flac_as_is: bool,
    /// iPod OS で動画を変換するときの大きさ ("640" / "320")
    #[serde(default)]
    pub video_size: Option<String>,
    /// 写真を入れるアルバムの名前 (写真の画面のアルバムに落としたとき)。無ければフォルダの名前
    #[serde(default)]
    pub photo_album: Option<String>,
    /// 動画の置き場所 (ビデオの画面で開いているところ: ムービー・番組など)。無ければ動画のタグのまま
    #[serde(default)]
    pub video_placement: VideoPlacement,
    /// カスタムの変換先 (変換先が "custom:<id>" のとき、ここから探す)
    #[serde(default)]
    pub custom_converts: Vec<CustomConvert>,
    /// アルバムアーティストのタグをアーティストのタグに変換して送る (`AddOptions::album_artist_to_artist`。iPod OS だけ。
    /// コンピレーション・ポッドキャスト・オーディオブックは変換しない)
    #[serde(default)]
    pub album_artist_to_artist: bool,
}

impl TransferOptions {
    /// 変換先の文字列を読む。カスタムの変換先は `custom_converts` から探し、無い・使えないときはエラーにする
    /// (黙って別の形式で送らない)。組み込みの知らない値は None
    fn target(&self, s: Option<&str>) -> AppResult<Option<ConvertTarget>> {
        let Some(s) = s else { return Ok(None) };
        let Some(id) = s.strip_prefix("custom:") else { return Ok(ConvertTarget::parse(s)) };
        let c = self.custom_converts.iter().find(|c| c.id == id).ok_or_else(|| AppError::msg(t!("カスタムの変換先が見つかりません (設定 → 変換 で選び直してください)")))?;
        c.target().map(Some)
    }

    fn to_add_options(&self) -> AppResult<AddOptions> {
        let lossless_to = self.target(self.lossless_to.as_deref())?.unwrap_or(ConvertTarget::LOSSLESS_DEFAULT);
        let lossy_to = self.target(self.lossy_to.as_deref())?.unwrap_or(ConvertTarget::LOSSY_DEFAULT);
        let convert_all_to = self.target(self.convert_all_to.as_deref())?;
        Ok(AddOptions {
            skip_duplicates: self.skip_duplicates,
            replace_duplicates: self.replace_duplicates,
            auto_reading: self.auto_reading,
            artwork: self.artwork,
            lossless_to,
            lossy_to,
            convert_all_to,
            shrink_artwork: self.shrink_artwork.then(|| ipod_core::media::cover::embed_size(self.artwork_size)),
            flac_as_is: self.flac_as_is,
            album_artist_to_artist: self.album_artist_to_artist,
        })
    }

    fn to_video_options(&self) -> VideoOptions {
        VideoOptions {
            size: self.video_size.as_deref().and_then(VideoSize::parse).unwrap_or_default(),
            skip_duplicates: self.skip_duplicates || self.replace_duplicates,
            artwork: self.artwork,
            placement: self.video_placement.clone(),
        }
    }
}

/// 転送するもの (ドロップしたファイル・フォルダを分けたもの)
#[derive(Debug, Clone, PartialEq)]
enum Item {
    Audio(PathBuf),
    Video(PathBuf),
    /// 写真。フォルダから拾ったものは、そのフォルダの名前のアルバムに入れる
    Photo { path: PathBuf, album: Option<String> },
}

impl Item {
    fn path(&self) -> &Path {
        match self {
            Item::Audio(p) | Item::Video(p) | Item::Photo { path: p, .. } => p,
        }
    }
}

#[derive(Serialize)]
pub struct ConversionCount {
    /// 可逆圧縮 (FLAC / APE など) で、変換して送る曲
    pub lossless: usize,
    /// 非可逆 (Ogg / Opus / WMA など) で、変換して送る曲
    pub lossy: usize,
}

pub struct Transfer {
    session: Arc<LibrarySession>,
    ffmpeg: Arc<Ffmpeg>,
    pc_artwork: Arc<PcArtwork>,
    events: Arc<dyn EventSink>,
    cancel: Arc<AtomicBool>,
    removal: Arc<RemovalAnswer>,
}

/// アルバム単位の上書きで、今回書かなかった曲を消すかの返事 (画面の確認から)
#[derive(Default)]
struct RemovalAnswer {
    slot: std::sync::Mutex<Option<bool>>,
    changed: std::sync::Condvar,
}

/// 確認を待つ時間の上限。答えが無ければ消さない
const REMOVAL_WAIT: std::time::Duration = std::time::Duration::from_secs(30 * 60);

impl Transfer {
    pub fn new(session: Arc<LibrarySession>, ffmpeg: Arc<Ffmpeg>, pc_artwork: Arc<PcArtwork>, events: Arc<dyn EventSink>) -> Self {
        Transfer { session, ffmpeg, pc_artwork, events, cancel: Arc::default(), removal: Arc::default() }
    }

    /// 転送する前に、iPod OS モードで変換が要る曲を数える (変換先を選んでもらうため)。フォルダは中の曲を数える。
    /// `flac_as_is` なら、変換せずに送る FLAC は数えない
    pub fn count_conversions(&self, paths: &[String], flac_as_is: bool) -> ConversionCount {
        let mut c = ConversionCount { lossless: 0, lossy: 0 };
        let opts = AddOptions { flac_as_is, ..Default::default() };
        for f in expand_paths(paths).into_iter().filter_map(|i| if let Item::Audio(p) = i { Some(p) } else { None }) {
            if flac_as_is && self.session.try_read(|lib| lib.keeps_flac(&f, &opts)).unwrap_or(false) {
                continue;
            }
            match media::classify(&f) {
                Ok(Format::ConvertLossless) => c.lossless += 1,
                Ok(Format::ConvertLossy) => c.lossy += 1,
                _ => {}
            }
        }
        c
    }

    /// 転送を別のスレッドで始め、曲の数を返す。経過と結果はイベントで知らせる
    pub fn start(&self, paths: &[String], playlist_id: Option<&str>, options: &TransferOptions) -> AppResult<usize> {
        let opts = options.to_add_options()?;
        let vopts = options.to_video_options();
        let album = options.photo_album.clone().filter(|a| !a.trim().is_empty());
        let playlist = parse_opt_id(playlist_id)?;
        let busy = self.session.try_begin_exclusive().ok_or_else(|| AppError::msg(t!("別の転送が進行中です")))?;
        let files = expand_paths(paths);
        if files.is_empty() {
            return Err(AppError::msg(t!("転送できるファイル (曲・動画・写真) が見つかりません")));
        }
        let total = files.len();
        let ffmpeg = self.ffmpeg.path();
        self.cancel.store(false, Ordering::SeqCst);
        let (session, pc_artwork, events, cancel, removal) =
            (self.session.clone(), self.pc_artwork.clone(), self.events.clone(), self.cancel.clone(), self.removal.clone());
        let by_album = options.duplicates_by_album;

        std::thread::spawn(move || {
            let mut summary = TransferSummary::default();
            let mut added_ids = Vec::new();
            // 先の曲をいくつか同時に変換しておく (iPod への書き込みは 1 曲ずつ順に)
            let audio = files.iter().map(|f| if let Item::Audio(p) = f { Some(p.clone()) } else { None }).collect();
            let ahead = Ahead::start(audio, session.clone(), ffmpeg.clone(), opts.clone(), cancel.clone());
            // 重複をアルバム単位で判断するなら、転送を始めたときの iPod のアルバムを覚える
            let mut albums = (by_album && (opts.skip_duplicates || opts.replace_duplicates))
                .then(|| session.try_read(|lib| Albums::new(&lib.tracks(), opts.replace_duplicates)))
                .flatten();
            // 途中で止めた (取り消し・切断・容量不足) か。止めた転送ではアルバムの曲を消さない
            let mut stopped = false;
            for (i, item) in files.iter().enumerate() {
                if cancel.load(Ordering::SeqCst) {
                    summary.cancelled = true;
                    stopped = true;
                    break;
                }
                let f = item.path();
                let name = f.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let emit = |status, message, art, percent| {
                    events.emit(AppEvent::TransferProgress(TransferProgress {
                        index: i,
                        total,
                        file: name.clone(),
                        path: f.to_string_lossy().into_owned(),
                        status,
                        message,
                        art,
                        percent,
                    }));
                };
                let res: ipod_core::Result<&'static str> = match item {
                    Item::Audio(_) => {
                        emit("working", None, pc_artwork.thumbs_of(f).map(|(_, t)| t.small.clone()), None);
                        // アルバム単位: iPod にあるアルバム (スキップ)・同じ転送の中の別の版の曲は送らない
                        let decision = albums.as_mut().map(|a| a.decide(f));
                        let album = match &decision {
                            Some(Decision::Send(key)) => key.clone(),
                            _ => None,
                        };
                        let other_release = matches!(decision, Some(Decision::Skip { other_release: true }));
                        let res = if let Some(Decision::Skip { .. }) = decision {
                            // 変換は待たない。プレイリストへの転送なら、曲ごとに一致した iPod の曲だけを足す
                            ahead.discard(i);
                            let dup = playlist.and_then(|_| session.try_write(|lib| lib.duplicate_id(f)).flatten());
                            Ok(AddOutcome::Duplicate { title: String::new(), id: dup.map(|d| d.to_string()).unwrap_or_default() })
                        } else {
                            // 変換しておいたものがあれば使う (無ければ今までどおり書き込むときに変換する)
                            let pre = ahead.take(i);
                            session
                                .try_write(|lib| lib.add_file_preconverted(f, ffmpeg.as_deref(), &opts, pre.as_ref()))
                                .unwrap_or(Err(ipod_core::Error::Disconnected))
                        };
                        if let Some(a) = albums.as_mut() {
                            match &res {
                                Ok(AddOutcome::Added { track, .. } | AddOutcome::Replaced { track, .. }) => {
                                    a.wrote(track.id.parse::<u64>().unwrap_or(0))
                                }
                                // 送れなかった曲のアルバムは、古い曲を消さない
                                Err(_) => {
                                    if let Some(k) = &album {
                                        a.failed(k);
                                    }
                                }
                                _ => {}
                            }
                        }
                        res.map(|out| match out {
                            AddOutcome::Added { track, .. } => {
                                summary.added += 1;
                                added_ids.push(track.id.parse::<u64>().unwrap_or(0));
                                "added"
                            }
                            AddOutcome::Duplicate { id, .. } if id.is_empty() => {
                                summary.duplicates += 1;
                                "duplicate"
                            }
                            AddOutcome::Duplicate { id, .. } => {
                                summary.duplicates += 1;
                                // プレイリストに転送した場合は、iPod にある方の曲を追加する (選んだ曲がプレイリストから漏れないように)
                                added_ids.push(id.parse::<u64>().unwrap_or(0));
                                "duplicate"
                            }
                            AddOutcome::Replaced { track, .. } => {
                                summary.replaced += 1;
                                // プレイリストに転送した場合は、置き換えた曲も追加する (既に入っていれば何もしない)
                                added_ids.push(track.id.parse::<u64>().unwrap_or(0));
                                "replaced"
                            }
                        })
                        // 別の版として送らなかった曲は iPod に入っていないので、画面では「転送済み」にしない
                        .map(|status| if other_release { "skipped" } else { status })
                    }
                    Item::Video(_) => {
                        ahead.take(i);
                        emit("working", None, None, None);
                        // 変換の進み具合は 0.25 秒ごとまでに間引いて知らせる
                        let last = std::cell::Cell::new(std::time::Instant::now());
                        let report = |p: f32| {
                            if last.get().elapsed().as_millis() >= 250 || p >= 1.0 {
                                last.set(std::time::Instant::now());
                                emit("converting", None, None, Some(p));
                            }
                        };
                        let cancelled = || cancel.load(Ordering::SeqCst);
                        let progress = Progress { report: &report, cancelled: &cancelled };
                        // 変換は数分かかることがあるので iPod の lock の外で行う (その間も一覧やジャケットを読めるように)
                        let ff = ffmpeg.as_deref();
                        (|| {
                            let mut info = media::video::probe(f, ff)?;
                            media::video::apply_placement(&mut info.tags, &vopts.placement);
                            if !info.has_video() {
                                return Err(ipod_core::Error::Media(t!("映像が見つかりません")));
                            }
                            let checked = session.try_read(|lib| {
                                let target = lib.video_target(vopts.size)?;
                                Ok((target, vopts.skip_duplicates.then(|| lib.video_duplicate(f, &info)).flatten()))
                            });
                            let (target, dup) = checked.unwrap_or(Err(ipod_core::Error::Disconnected))?;
                            if dup.is_some() {
                                summary.duplicates += 1;
                                return Ok("duplicate");
                            }
                            let prepared = media::video::prepare(f, ff, target, info, vopts.artwork, &progress)?;
                            session
                                .try_write(|lib| lib.add_prepared_video(f, &prepared))
                                .unwrap_or(Err(ipod_core::Error::Disconnected))?;
                            summary.videos += 1;
                            Ok("added")
                        })()
                    }
                    Item::Photo { album: from_folder, .. } => {
                        ahead.take(i);
                        emit("working", None, None, None);
                        let album = album.as_deref().or(from_folder.as_deref());
                        let res = session
                            .try_write(|lib| lib.add_photo(f, album, ffmpeg.as_deref()))
                            .unwrap_or(Err(ipod_core::Error::Disconnected));
                        res.map(|out| match out {
                            PhotoOutcome::Added { .. } => {
                                summary.photos += 1;
                                "added"
                            }
                            PhotoOutcome::Duplicate => {
                                summary.duplicates += 1;
                                "duplicate"
                            }
                        })
                    }
                };
                match res {
                    Ok(status) => emit(status, None, None, None),
                    Err(ipod_core::Error::Cancelled) => {
                        summary.cancelled = true;
                        stopped = true;
                        emit("error", Some(ipod_core::Error::Cancelled.to_string()), None, None);
                        break;
                    }
                    Err(e) => {
                        summary.errors.push(format!("{name}: {e}"));
                        emit("error", Some(e.to_string()), None, None);
                        if matches!(e, ipod_core::Error::Disconnected | ipod_core::Error::NoSpace) {
                            stopped = true;
                            break;
                        }
                    }
                }
            }
            // 変換の係を止め、使わなかった一時ファイルを消す
            drop(ahead);
            summary.albums_on_ipod = albums.as_ref().map(Albums::labels).unwrap_or_default();
            summary.albums_other_release = albums.as_ref().map(Albums::other_releases).unwrap_or_default();
            // アルバム単位の上書き: iPod にあったアルバムの、今回書かなかった曲を、画面で確かめてから消す (選んだ版に入れ替える)。
            // 最後の曲の途中で取り消した場合も消さないように、取り消しをもう一度見る
            if cancel.load(Ordering::SeqCst) {
                summary.cancelled = true;
                stopped = true;
            }
            let leftovers = if stopped { Vec::new() } else { albums.as_ref().map(Albums::leftovers).unwrap_or_default() };
            let remove: Vec<u64> = if !leftovers.is_empty() && ask_removal(&events, &removal, &cancel, &leftovers) {
                leftovers.iter().flat_map(|l| l.ids.iter().copied()).collect()
            } else {
                Vec::new()
            };
            let rbdb = session.try_write(|lib| {
                if !remove.is_empty() {
                    match lib.remove_tracks(&remove) {
                        Ok(n) => summary.removed = n,
                        Err(e) => summary.errors.push(e.to_string()),
                    }
                }
                if let Some(pl) = playlist {
                    if let Err(e) = lib.add_to_playlist(pl, &added_ids) {
                        summary.errors.push(e.to_string());
                    }
                }
                if lib.is_dirty() {
                    if let Err(e) = lib.save() {
                        summary.save_error = Some(e.to_string());
                    }
                }
                lib.take_rockbox_db_request()
            });
            session.request_rockbox_db(rbdb.flatten());
            session.clear_artwork_cache();
            drop(busy);
            events.emit(AppEvent::TransferDone(summary));
        });
        Ok(total)
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.removal.changed.notify_all();
    }

    /// アルバム単位の上書きで、今回書かなかった曲を消すかの返事 (画面の確認から)
    pub fn answer_album_removal(&self, remove: bool) {
        *self.removal.slot.lock().unwrap() = Some(remove);
        self.removal.changed.notify_all();
    }

    /// iPod の曲を PC のフォルダにコピーする。名前は「アーティスト - 曲名」。コピーした数を返す
    pub fn export(&self, ids: &[String], dest: &str) -> AppResult<usize> {
        let ids = parse_ids(ids)?;
        self.session.read(|lib| {
            let tracks: HashMap<String, _> = lib.tracks().into_iter().map(|t| (t.id.clone(), t)).collect();
            let mut n = 0;
            for id in ids {
                let Some(src) = lib.track_file(id) else {
                    continue;
                };
                let Some(t) = tracks.get(&id.to_string()) else {
                    continue;
                };
                let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("mp3");
                let dst = unique_path(Path::new(dest), &export_stem(&t.artist, &t.title), ext);
                std::fs::copy(&src, &dst)?;
                n += 1;
            }
            Ok(n)
        })
    }
}

/// 消す曲を画面に見せて、消してよいか聞く (返事を待つ)。取り消し・答えが無いまま時間切れなら消さない
fn ask_removal(events: &Arc<dyn EventSink>, answer: &RemovalAnswer, cancel: &AtomicBool, leftovers: &[Leftover]) -> bool {
    *answer.slot.lock().unwrap() = None;
    events.emit(AppEvent::AlbumRemoval(AlbumRemoval {
        albums: leftovers.iter().map(|l| AlbumRemovalItem { name: l.name.clone(), count: l.ids.len() }).collect(),
    }));
    let started = std::time::Instant::now();
    let mut slot = answer.slot.lock().unwrap();
    loop {
        if let Some(remove) = *slot {
            return remove;
        }
        if cancel.load(Ordering::SeqCst) || started.elapsed() >= REMOVAL_WAIT {
            return false;
        }
        slot = answer.changed.wait_timeout(slot, std::time::Duration::from_millis(500)).unwrap().0;
    }
}

/// ドロップされたファイル / フォルダを、送れるもの (曲・動画・写真) に分ける。
/// フォルダの中の画像は、曲の無いフォルダのものだけ写真にする (曲のフォルダの画像はジャケット)。
/// アルバムは、落としたフォルダからの場所 ("旅行" / 中のフォルダなら "旅行/2024")。Rockbox は階層のまま、iPod OS は 1 つの名前にする
fn expand_paths(paths: &[String]) -> Vec<Item> {
    let classify = |p: PathBuf| -> Option<Item> {
        if media::video::is_video_file(&p) {
            Some(Item::Video(p))
        } else if media::is_audio_file(&p) {
            Some(Item::Audio(p))
        } else if media::photo::is_photo_file(&p) {
            Some(Item::Photo { path: p, album: None })
        } else {
            None
        }
    };
    let mut out = Vec::new();
    for p in paths {
        let p = PathBuf::from(p);
        if !p.is_dir() {
            out.extend(classify(p));
            continue;
        }
        let files = ipod_core::pc::folder::all_files(&p);
        let audio_dirs: std::collections::HashSet<PathBuf> =
            files.iter().filter(|f| media::is_audio_file(f)).filter_map(|f| f.parent().map(Path::to_path_buf)).collect();
        for f in files {
            match classify(f) {
                Some(Item::Photo { path, .. }) => {
                    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
                    if audio_dirs.contains(&dir) || media::photo::is_cover_name(&path) {
                        continue;
                    }
                    let base = p.parent().unwrap_or(&p);
                    let album = dir
                        .strip_prefix(base)
                        .ok()
                        .map(|r| r.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"))
                        .filter(|a| !a.is_empty());
                    out.push(Item::Photo { path, album });
                }
                Some(i) => out.push(i),
                None => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_folders_and_sorts_kinds() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("album")).unwrap();
        std::fs::create_dir_all(d.path().join("旅行/2024")).unwrap();
        std::fs::write(d.path().join("album/01.mp3"), b"").unwrap();
        std::fs::write(d.path().join("album/cover.jpg"), b"").unwrap();
        std::fs::write(d.path().join("album/booklet.jpg"), b"").unwrap();
        std::fs::write(d.path().join("旅行/IMG_1.jpg"), b"").unwrap();
        std::fs::write(d.path().join("旅行/folder.jpg"), b"").unwrap();
        std::fs::write(d.path().join("旅行/clip.mpg"), b"").unwrap();
        std::fs::write(d.path().join("旅行/2024/IMG_2.jpg"), b"").unwrap();
        std::fs::write(d.path().join("single.flac"), b"").unwrap();
        std::fs::write(d.path().join("photo.png"), b"").unwrap();
        std::fs::write(d.path().join("notes.txt"), b"").unwrap();
        let s = |p: &str| d.path().join(p).to_string_lossy().into_owned();
        let files = expand_paths(&[s("album"), s("旅行"), s("single.flac"), s("photo.png"), s("notes.txt")]);
        assert_eq!(
            files,
            vec![
                Item::Audio(d.path().join("album/01.mp3")),
                Item::Photo { path: d.path().join("旅行/2024/IMG_2.jpg"), album: Some("旅行/2024".into()) },
                Item::Photo { path: d.path().join("旅行/IMG_1.jpg"), album: Some("旅行".into()) },
                Item::Video(d.path().join("旅行/clip.mpg")),
                Item::Audio(d.path().join("single.flac")),
                Item::Photo { path: d.path().join("photo.png"), album: None },
            ]
        );
    }
}
