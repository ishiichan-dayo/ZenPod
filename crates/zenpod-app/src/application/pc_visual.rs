//! PC の登録フォルダの動画と写真 (配布リポジトリの Issue #34): 一覧・一覧の画像・大きく見る画像。
//! 見る・再生する・iPod に送るだけで、PC のファイルは書き換えない。
//!
//! 候補は曲の読み込み (`PcLibrary::scan`) のフォルダの走査で集めて覚えておき、ビデオ・写真の画面ではたどり直さない。
//! 一覧の画像は作るのが重い (写真のデコード・動画の 1 コマ) ので、作ったものはファイルの場所・大きさ・更新日時を
//! キーにしてキャッシュのフォルダ (media-thumbs) に置き、次からは読むだけにする

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use ipod_core::domain::photo::PhotoLibrary;
use ipod_core::domain::video::VideoView;
use ipod_core::media;
use ipod_core::pc::visual::{self, MediaFiles};
use ipod_core::t;

use super::events::{AppEvent, PcMedia, PcVideoInfo};
use super::ffmpeg::Ffmpeg;
use super::ports::{AppDirs, EventSink, ThumbStore};
use super::prefs::Prefs;
use crate::error::{AppError, AppResult};

/// 写真の一覧の画像の短い辺 (px)。カードは 128〜256px 四方なので、高解像度の画面でも足りる大きさ
const PHOTO_THUMB: u32 = 320;
/// 動画の一覧の画像の長い辺 (px)。カードは幅 200〜300px
const VIDEO_THUMB: u32 = 640;
/// WebView がそのまま表示できない写真 (HEIC など) を大きく見るときの長い辺 (px)
const PHOTO_VIEW: u32 = 2560;

/// 大きく見る写真
pub struct PhotoBytes {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

pub struct PcVisual {
    prefs: Arc<Prefs>,
    dirs: Arc<dyn AppDirs>,
    events: Arc<dyn EventSink>,
    ffmpeg: Arc<Ffmpeg>,
    thumbs: Arc<dyn ThumbStore>,
    /// 登録フォルダ → 最後に走査したときの動画・写真の候補
    media: Mutex<HashMap<String, Arc<MediaFiles>>>,
}

impl PcVisual {
    pub fn new(prefs: Arc<Prefs>, dirs: Arc<dyn AppDirs>, events: Arc<dyn EventSink>, ffmpeg: Arc<Ffmpeg>, thumbs: Arc<dyn ThumbStore>) -> Self {
        PcVisual { prefs, dirs, events, ffmpeg, thumbs, media: Mutex::default() }
    }

    /// 動画の情報のキャッシュ (.mp4 が動画か曲かも覚える)
    pub(crate) fn video_cache(&self) -> Option<PathBuf> {
        self.dirs.cache_dir().map(|d| d.join("pc-videos-v1.json"))
    }

    fn check_registered(&self, folder: &str) -> AppResult<()> {
        if !self.prefs.pc_folders().iter().any(|f| f == folder) {
            return Err(AppError::msg(t!("登録したフォルダではありません")));
        }
        Ok(())
    }

    /// 曲の読み込みの走査で見つけた候補を覚え、数を画面に知らせる (サイドバーの「ビデオ」「写真」)
    pub(crate) fn remember(&self, folder: &str, found: &MediaFiles) {
        self.media.lock().unwrap().insert(folder.to_string(), Arc::new(found.clone()));
        self.events.emit(AppEvent::PcMedia(PcMedia { folder: folder.to_string(), videos: found.videos.len(), photos: found.photos.len(), audio: found.audio }));
    }

    /// 走査し終えたあと: もう無い動画の情報をキャッシュから外す
    pub(crate) fn forget_missing(&self, folder: &str, found: &MediaFiles) {
        let seen: Vec<&Path> = found.videos.iter().map(|(p, _, _)| p.as_path()).collect();
        visual::forget_missing(Path::new(folder), &seen, self.video_cache().as_deref());
    }

    /// 覚えている候補。まだ曲を読み込んでいなければ、たどって候補だけ集める
    fn files(&self, folder: &str) -> AppResult<Arc<MediaFiles>> {
        self.check_registered(folder)?;
        if let Some(m) = self.media.lock().unwrap().get(folder) {
            return Ok(m.clone());
        }
        let found = ipod_core::pc::folder::media_files(Path::new(folder), self.video_cache().as_deref())?;
        self.remember(folder, &found);
        Ok(Arc::new(found))
    }

    /// すぐ出す動画の一覧 (読んだことのある動画はその情報、無い動画はファイル名から。ファイルは開かない)
    pub fn cached_videos(&self, folder: &str) -> AppResult<Vec<VideoView>> {
        let files = self.files(folder)?;
        Ok(visual::known_videos(Path::new(folder), &files.videos, self.video_cache().as_deref()).0)
    }

    /// 動画の一覧。まだ読んでいない動画の情報を読み、読めた分を 0.3 秒ごとに `PcVideoInfo` で知らせる
    pub fn videos(&self, folder: &str) -> AppResult<Vec<VideoView>> {
        let files = self.files(folder)?;
        let root = Path::new(folder);
        let cache = self.video_cache();
        let (mut list, todo) = visual::known_videos(root, &files.videos, cache.as_deref());
        if todo.is_empty() {
            return Ok(list);
        }
        let threads = if ipod_core::pc::netfs::is_network_path(root) { 8 } else { 4 };
        let batch = Mutex::new((Vec::new(), std::time::Instant::now()));
        let flush = |force: bool| {
            let mut b = batch.lock().unwrap();
            if !b.0.is_empty() && (force || b.1.elapsed().as_millis() >= 300) {
                let videos = std::mem::take(&mut b.0);
                b.1 = std::time::Instant::now();
                self.events.emit(AppEvent::PcVideoInfo(PcVideoInfo { folder: folder.to_string(), videos }));
            }
        };
        let ff = self.ffmpeg.path();
        let read = visual::read_videos(root, &files.videos, &todo, cache.as_deref(), ff.as_deref(), threads, |v| {
            batch.lock().unwrap().0.push(v.clone());
            flush(false);
        });
        flush(true);
        for (i, v) in read {
            list[i] = v;
        }
        Ok(list)
    }

    /// 写真とアルバム (フォルダ)。ファイルは開かない
    pub fn photos(&self, folder: &str) -> AppResult<PhotoLibrary> {
        let files = self.files(folder)?;
        Ok(visual::photo_library(Path::new(folder), &files.photos))
    }

    /// 登録フォルダの中の動画・写真の場所 (画面から受け取った場所を確かめる)
    pub fn location(&self, path: &str) -> AppResult<PathBuf> {
        let p = PathBuf::from(path);
        if !self.prefs.pc_scope().allows_media(&p) || !p.is_file() {
            return Err(AppError::msg(t!("登録したフォルダの動画・写真ではありません")));
        }
        Ok(p)
    }

    /// 縮小画像のキャッシュのキー (ファイルの場所・大きさ・更新日時が同じ間だけ使う)
    fn thumb_key(path: &Path) -> Option<String> {
        let m = std::fs::metadata(path).ok()?;
        let ns = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let k = media::cover::content_key(format!("{}\0{}\0{ns}", path.to_string_lossy(), m.len()).as_bytes());
        Some(format!("m{k}"))
    }

    /// キャッシュにあればそれ、無ければ `make` で作って覚える。data URL で返す
    fn cached_thumb(&self, path: &Path, size: u32, make: impl FnOnce() -> Option<Vec<u8>>) -> Option<String> {
        let key = Self::thumb_key(path)?;
        let jpeg = match self.thumbs.load(&key, &[size]).and_then(|mut v| v.pop()) {
            Some(hit) => hit,
            None => {
                let made = make()?;
                self.thumbs.save(&key, &[size], std::slice::from_ref(&made));
                made
            }
        };
        Some(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(&jpeg)))
    }

    /// 動画の一覧の画像: 埋め込みの画像 (MP4 の covr) か、ffmpeg で取り出した 1 コマ
    pub fn video_thumb(&self, path: &str) -> Option<String> {
        let p = self.location(path).ok()?;
        self.cached_thumb(&p, VIDEO_THUMB, || {
            let ff = self.ffmpeg.path();
            let info = media::video::probe_quick(&p, ff.as_deref()).ok()?;
            let jpeg = media::video::thumbnail(ff.as_deref(), &p, &info)?;
            // 埋め込みの画像は大きいことがある (ポスターの原寸など) ので縮める。1 コマは ffmpeg が 640px に縮めてある
            Some(media::photo::shrink_bytes(&jpeg, VIDEO_THUMB).unwrap_or(jpeg))
        })
    }

    /// 写真の一覧の画像
    pub fn photo_thumb(&self, path: &str) -> Option<String> {
        let p = self.location(path).ok()?;
        let ff = self.ffmpeg.path();
        self.cached_thumb(&p, PHOTO_THUMB, || media::photo::thumbnail(&p, ff.as_deref(), PHOTO_THUMB))
    }

    /// 大きく見る写真: WebView がそのまま表示できる形式はファイルのまま、ほか (HEIC など) は JPEG にして
    pub fn photo_bytes(&self, path: &Path) -> AppResult<PhotoBytes> {
        let p = self.location(&path.to_string_lossy())?;
        if let Some(mime) = media::photo::web_mime(&p) {
            return Ok(PhotoBytes { mime, bytes: std::fs::read(&p)? });
        }
        let jpeg = media::photo::viewable_jpeg(&p, self.ffmpeg.path().as_deref(), PHOTO_VIEW)
            .ok_or_else(|| AppError::msg(t!("画像を読めません: {e}", e = p.extension().and_then(|e| e.to_str()).unwrap_or("?"))))?;
        Ok(PhotoBytes { mime: "image/jpeg", bytes: jpeg })
    }
}
