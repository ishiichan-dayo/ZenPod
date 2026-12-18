//! PC の登録フォルダの動画と写真 (配布リポジトリの Issue #34)。
//!
//! 候補は曲を読むときのフォルダの走査で拡張子から集める (`folder::scan_with_media`。ファイルは開かない)。
//! 動画の情報 (題名・種類・長さなど) はビデオの画面を開いたときに読み、更新日時と大きさが同じ間は
//! キャッシュ (pc-videos-v1.json) を使う。写真はファイルを開かずに一覧にする (名前・大きさ・更新日時)

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::domain::photo::{PhotoAlbumView, PhotoLibrary, PhotoView};
use crate::domain::video::{VideoKind, VideoView};
use crate::media;

/// ファイルの場所・更新日時・大きさ (フォルダを読んだときの情報)
pub type FileStat = (PathBuf, SystemTime, u64);

/// フォルダの中の動画と写真の候補
#[derive(Debug, Default, Clone)]
pub struct MediaFiles {
    pub videos: Vec<FileStat>,
    pub photos: Vec<FileStat>,
    /// 曲の候補の数 (曲の無いフォルダは、開いたらすぐビデオ・写真を出すため)
    pub audio: usize,
}

/// 画面に渡す動画・写真の ID の頭 (曲と同じく "pc:<場所>")
pub const ID_PREFIX: &str = "pc:";
/// 写真のアルバム (フォルダ) の ID の頭
pub const ALBUM_PREFIX: &str = "pcd:";

/// 一覧のための動画の情報 (キャッシュに置く)
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct VideoMeta {
    title: String,
    kind: VideoKind,
    artist: String,
    album: String,
    album_artist: String,
    genre: String,
    year: u32,
    show: String,
    season: u32,
    episode: u32,
    episode_id: String,
    network: String,
    description: String,
    sort_title: String,
    sort_show: String,
    duration_ms: u32,
}

#[derive(Serialize, Deserialize)]
struct CacheEntry {
    mtime: u64,
    size: u64,
    /// 映像があるか (.mp4 / .webm は曲のこともある)
    video: bool,
    /// 読めた情報 (映像があるかだけ調べたときは None)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    meta: Option<VideoMeta>,
}

/// キャッシュの読み書きは 1 つずつ (曲の走査とビデオの画面の読み込みが重なっても、片方の結果を消さない)
static CACHE_LOCK: Mutex<()> = Mutex::new(());

fn secs(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn load_cache(path: Option<&Path>) -> HashMap<String, CacheEntry> {
    path.and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// `update` で変えた分をキャッシュに書く (読んでから書くまで lock を持つ)
fn update_cache(path: Option<&Path>, update: impl FnOnce(&mut HashMap<String, CacheEntry>)) {
    let Some(p) = path else { return };
    let _g = CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cache = load_cache(Some(p));
    update(&mut cache);
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_vec(&cache) {
        // 書きかけで落ちても前のものが残るように、別の名前に書いてから置き換える
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, p);
        }
    }
}

fn key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// 曲の拡張子でもある動画の拡張子 (.mp4 / .webm。中身を見て決める)
fn ambiguous(path: &Path) -> bool {
    media::is_audio_file(path) && media::video::has_video_ext(path)
}

/// 曲の候補のうち、映像のある .mp4 / .webm を動画の候補へ移す。中身を見た結果はキャッシュに覚え、
/// 変わっていないファイルは開かない。MP4 は映像を調べるときに情報も読めるので一緒に覚える
pub fn split_videos(audio: &mut Vec<FileStat>, videos: &mut Vec<FileStat>, cache_path: Option<&Path>, threads: usize) {
    let candidates: Vec<usize> = (0..audio.len()).filter(|&i| ambiguous(&audio[i].0)).collect();
    if candidates.is_empty() {
        return;
    }
    let cache = {
        let _g = CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        load_cache(cache_path)
    };
    let mut is_video: HashMap<usize, bool> = HashMap::new();
    let mut todo = Vec::new();
    for i in candidates {
        let (p, m, size) = &audio[i];
        match cache.get(&key(p)) {
            Some(c) if c.mtime == secs(*m) && c.size == *size => {
                is_video.insert(i, c.video);
            }
            _ => todo.push(i),
        }
    }
    drop(cache);
    if !todo.is_empty() {
        let next = AtomicUsize::new(0);
        let found: Vec<(usize, bool, Option<VideoMeta>)> = std::thread::scope(|sc| {
            let handles: Vec<_> = (0..threads.clamp(1, todo.len()))
                .map(|_| {
                    let (todo, next, audio) = (&todo, &next, &*audio);
                    sc.spawn(move || {
                        let mut got = Vec::new();
                        while let Some(&i) = todo.get(next.fetch_add(1, Ordering::Relaxed)) {
                            let p = &audio[i].0;
                            let (video, meta) = if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("webm")) {
                                (media::video::matroska_has_video(p).unwrap_or(false), None)
                            } else {
                                match media::video::probe_mp4(p) {
                                    Some(info) if info.has_video() => (true, Some(meta_from_info(p, &info))),
                                    _ => (false, None),
                                }
                            };
                            got.push((i, video, meta));
                        }
                        got
                    })
                })
                .collect();
            handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        update_cache(cache_path, |c| {
            for (i, video, meta) in &found {
                let (p, m, size) = &audio[*i];
                c.insert(key(p), CacheEntry { mtime: secs(*m), size: *size, video: *video, meta: meta.clone() });
            }
        });
        for (i, video, _) in found {
            is_video.insert(i, video);
        }
    }
    let mut kept = Vec::with_capacity(audio.len());
    for (i, f) in std::mem::take(audio).into_iter().enumerate() {
        if is_video.get(&i).copied().unwrap_or(false) {
            videos.push(f);
        } else {
            kept.push(f);
        }
    }
    *audio = kept;
    videos.sort_by(|a, b| a.0.cmp(&b.0));
}

/// 画像の候補のうち、写真として見せるもの: 曲の無いフォルダの画像 (曲のフォルダの画像はジャケット)。
/// cover.jpg などのジャケットの名前の画像も外す (転送のときの振り分けと同じ)
pub fn photo_files(images: Vec<FileStat>, audio: &[FileStat]) -> Vec<FileStat> {
    let audio_dirs: HashSet<&Path> = audio.iter().filter_map(|(p, _, _)| p.parent()).collect();
    images
        .into_iter()
        .filter(|(p, _, _)| !p.parent().is_some_and(|d| audio_dirs.contains(d)) && !media::photo::is_cover_name(p))
        .collect()
}

fn stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// ファイル名の "S01E02" (大文字小文字は問わない) を探す。(その前の文字, シーズン, 話数)
/// 名前の中の "S01E02": (その前の番組名, シーズン, 話, "S01E02" の始まりの位置)
fn episode_in_name(name: &str) -> Option<(String, u32, u32, usize)> {
    let b = name.as_bytes();
    for i in 0..b.len() {
        if !b[i].eq_ignore_ascii_case(&b's') || (i > 0 && b[i - 1].is_ascii_alphanumeric()) {
            continue;
        }
        let digits = |from: usize| {
            let n = b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
            (n > 0 && n <= 3).then(|| (name[from..from + n].parse::<u32>().ok(), from + n))
        };
        let Some((Some(season), at)) = digits(i + 1) else { continue };
        if at >= b.len() || !b[at].eq_ignore_ascii_case(&b'e') {
            continue;
        }
        let Some((Some(episode), end)) = digits(at + 1) else { continue };
        if end < b.len() && b[end].is_ascii_digit() {
            continue;
        }
        let prefix = name[..i].trim_matches(|c: char| c == '.' || c == '_' || c == '-' || c == ' ').replace(['.', '_'], " ");
        return Some((prefix.trim().to_string(), season, episode, i));
    }
    None
}

/// タグの無い動画: 題名はファイル名。名前に "S01E02" があればテレビ番組 (番組名は名前のその前、無ければ入っているフォルダ)
fn meta_from_name(path: &Path, root: Option<&Path>) -> VideoMeta {
    let title = stem(path);
    let mut m = VideoMeta { title: title.clone(), ..Default::default() };
    if let Some((prefix, season, episode, at)) = episode_in_name(&title) {
        let folder = path.parent().filter(|d| root.is_none_or(|r| *d != r)).and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned());
        // 名前の頭が番組名なら、題は残り ("Kitchen Lab S01E02" → 番組 "Kitchen Lab"・題 "S01E02")
        if !prefix.is_empty() {
            m.title = title[at..].to_string();
        }
        let show = if prefix.is_empty() { folder.unwrap_or_default() } else { prefix };
        if !show.is_empty() {
            m.kind = VideoKind::TvShow;
            m.show = show;
            m.season = season;
            m.episode = episode;
        }
    }
    m
}

fn meta_from_info(path: &Path, info: &media::video::VideoInfo) -> VideoMeta {
    let t = &info.tags;
    let s = |v: &Option<String>| v.clone().filter(|x| !x.trim().is_empty()).unwrap_or_default();
    let tagged = t.title.as_deref().is_some_and(|x| !x.trim().is_empty()) || t.media_kind.is_some() || t.show.is_some();
    // タグが無ければファイル名から (S01E02 ならテレビ番組)
    let mut m = if tagged { VideoMeta { title: s(&t.title), ..Default::default() } } else { meta_from_name(path, None) };
    if m.title.is_empty() {
        m.title = stem(path);
    }
    if tagged {
        m.kind = VideoKind::from_tags(t.media_kind, t.show.as_deref().is_some_and(|x| !x.trim().is_empty()));
        m.show = s(&t.show);
        m.season = t.season;
        m.episode = t.episode;
    }
    m.artist = s(&t.artist);
    m.album = s(&t.album);
    m.album_artist = s(&t.album_artist);
    m.genre = s(&t.genre);
    m.year = t.year;
    m.episode_id = s(&t.episode_id);
    m.network = s(&t.network);
    m.description = s(&t.description);
    m.sort_title = s(&t.sort_title);
    m.sort_show = s(&t.sort_show);
    m.duration_ms = info.duration_ms;
    m
}

fn view(path: &Path, mtime: SystemTime, size: u64, m: VideoMeta) -> VideoView {
    VideoView {
        id: format!("{ID_PREFIX}{}", path.to_string_lossy()),
        title: m.title,
        kind: m.kind,
        artist: m.artist,
        album: m.album,
        album_artist: m.album_artist,
        genre: m.genre,
        year: m.year,
        sort_title: m.sort_title,
        sort_show: m.sort_show,
        show: m.show,
        season: m.season,
        episode: m.episode,
        episode_id: m.episode_id,
        network: m.network,
        description: m.description,
        duration_ms: m.duration_ms,
        size,
        date_added: secs(mtime) as i64,
        date_modified: secs(mtime) as i64,
        ..Default::default()
    }
}

/// すぐ出す一覧: キャッシュにある動画はその情報、無い動画はファイル名から (ファイルは開かない。長さは 0)。
/// 2 つ目は情報を読み直す必要がある動画の番号 (`read_videos` に渡す)
pub fn known_videos(root: &Path, files: &[FileStat], cache_path: Option<&Path>) -> (Vec<VideoView>, Vec<usize>) {
    let cache = {
        let _g = CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        load_cache(cache_path)
    };
    let mut todo = Vec::new();
    let list = files
        .iter()
        .enumerate()
        .map(|(i, (p, m, size))| {
            let hit = cache.get(&key(p)).filter(|c| c.mtime == secs(*m) && c.size == *size).and_then(|c| c.meta.clone());
            let meta = hit.unwrap_or_else(|| {
                todo.push(i);
                meta_from_name(p, Some(root))
            });
            view(p, *m, *size, meta)
        })
        .collect();
    (list, todo)
}

/// 動画の情報を読む (`todo` は `known_videos` の 2 つ目)。MP4 と .mpg は自前で、ほかは ffmpeg があれば ffmpeg に聞く
/// (無ければファイル名だけ。覚えないので、ffmpeg を入れたあとに読み直す)。読めるたびに `on_read` を呼ぶ (複数のスレッドから)
pub fn read_videos(
    root: &Path,
    files: &[FileStat],
    todo: &[usize],
    cache_path: Option<&Path>,
    ffmpeg: Option<&Path>,
    threads: usize,
    on_read: impl Fn(&VideoView) + Sync,
) -> Vec<(usize, VideoView)> {
    if todo.is_empty() {
        return Vec::new();
    }
    let next = AtomicUsize::new(0);
    let read: Vec<(usize, VideoView, Option<VideoMeta>)> = std::thread::scope(|sc| {
        let handles: Vec<_> = (0..threads.clamp(1, todo.len()))
            .map(|_| {
                let (next, on_read) = (&next, &on_read);
                sc.spawn(move || {
                    let mut got = Vec::new();
                    while let Some(&i) = todo.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let (p, m, size) = &files[i];
                        let info = media::video::probe_mp4(p)
                            .or_else(|| media::video::ROCKBOX_EXTS.contains(&p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default().as_str()).then(|| media::video::probe_mpeg_ps(p)).flatten())
                            .or_else(|| ffmpeg.and_then(|ff| media::video::probe_ffmpeg(ff, p).ok()));
                        let meta = info.as_ref().map(|i| {
                            let mut meta = meta_from_info(p, i);
                            // 中身にタグが無ければ、ファイル名から決めたもの (番組名は入っているフォルダ) にそろえる
                            if !i.tags.title.as_deref().is_some_and(|x| !x.trim().is_empty()) && i.tags.media_kind.is_none() && i.tags.show.is_none() {
                                let d = meta.duration_ms;
                                meta = VideoMeta { duration_ms: d, ..meta_from_name(p, Some(root)) };
                            }
                            meta
                        });
                        let v = view(p, *m, *size, meta.clone().unwrap_or_else(|| meta_from_name(p, Some(root))));
                        on_read(&v);
                        got.push((i, v, meta));
                    }
                    got
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    update_cache(cache_path, |c| {
        for (i, _, meta) in &read {
            if let Some(meta) = meta {
                let (p, m, size) = &files[*i];
                c.insert(key(p), CacheEntry { mtime: secs(*m), size: *size, video: true, meta: Some(meta.clone()) });
            }
        }
    });
    read.into_iter().map(|(i, v, _)| (i, v)).collect()
}

/// キャッシュから、もう無いファイルの分を外す (登録フォルダの中で、今回の走査で見つからなかったもの)
pub fn forget_missing(root: &Path, seen: &[&Path], cache_path: Option<&Path>) {
    let seen: HashSet<String> = seen.iter().map(|p| key(p)).collect();
    let root = root.to_string_lossy().trim_end_matches(['/', '\\']).to_string();
    let stale = {
        let _g = CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        load_cache(cache_path).keys().any(|k| k.strip_prefix(&root).is_some_and(|r| r.starts_with(['/', '\\'])) && !seen.contains(k))
    };
    if stale {
        update_cache(cache_path, |c| c.retain(|k, _| !(k.strip_prefix(&root).is_some_and(|r| r.starts_with(['/', '\\'])) && !seen.contains(k))));
    }
}

/// 写真の一覧 (ファイルは開かない)。アルバムは `root` の中のフォルダ (階層のまま)。`root` の直下の写真はどのアルバムにも入らない。
/// 日時はファイルの更新日時、縦横は分からないので 0。並びは場所の順
pub fn photo_library(root: &Path, files: &[FileStat]) -> PhotoLibrary {
    let mut albums: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    let mut photos = Vec::with_capacity(files.len());
    let mut sorted: Vec<&FileStat> = files.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    for (p, m, size) in sorted {
        let id = format!("{ID_PREFIX}{}", p.to_string_lossy());
        if let Some(dir) = p.parent().filter(|d| *d != root && d.starts_with(root)) {
            // 写真の無い途中のフォルダもアルバムにする (中のアルバムを木で見せるため)
            let mut d = dir;
            while d != root && d.starts_with(root) {
                albums.entry(d.to_path_buf()).or_default();
                let Some(up) = d.parent() else { break };
                d = up;
            }
            albums.get_mut(dir).unwrap().push(id.clone());
        }
        photos.push(PhotoView {
            id,
            width: 0,
            height: 0,
            date: secs(*m) as i64,
            size: *size,
            name: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        });
    }
    let albums = albums
        .into_iter()
        .map(|(dir, photo_ids)| PhotoAlbumView {
            id: format!("{ALBUM_PREFIX}{}", dir.to_string_lossy()),
            name: dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            photo_ids,
            parent: dir.parent().filter(|d| *d != root && d.starts_with(root)).map(|d| format!("{ALBUM_PREFIX}{}", d.to_string_lossy())),
        })
        .collect();
    PhotoLibrary { photos, albums, supported: true }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stat(p: &Path) -> FileStat {
        let m = std::fs::metadata(p).unwrap();
        (p.to_path_buf(), m.modified().unwrap(), m.len())
    }

    #[test]
    fn finds_episodes_in_names() {
        assert_eq!(episode_in_name("Show.Name.S01E02.720p"), Some(("Show Name".into(), 1, 2, 10)));
        assert_eq!(episode_in_name("s2e10 Pilot"), Some(("".into(), 2, 10, 0)));
        assert_eq!(episode_in_name("Movies S1"), None);
        assert_eq!(episode_in_name("Glass1E2"), None, "単語の途中の s は見ない");
        assert_eq!(episode_in_name("Alien Romulus"), None);
    }

    #[test]
    fn names_without_tags() {
        let root = Path::new("/v");
        let m = meta_from_name(Path::new("/v/Dark/S01E03 Dark.mkv"), Some(root));
        assert_eq!((m.kind, m.show.as_str(), m.season, m.episode), (VideoKind::TvShow, "Dark", 1, 3));
        let m = meta_from_name(Path::new("/v/S01E03.mkv"), Some(root));
        assert_eq!(m.kind, VideoKind::Movie, "番組名が分からなければムービー");
        let m = meta_from_name(Path::new("/v/Show.Name.S02E05.Pilot.mkv"), Some(root));
        assert_eq!((m.show.as_str(), m.title.as_str()), ("Show Name", "S02E05.Pilot"), "番組名は題から除く");
        let m = meta_from_name(Path::new("/v/8 Mile.m4v"), Some(root));
        assert_eq!((m.kind, m.title.as_str()), (VideoKind::Movie, "8 Mile"));
    }

    #[test]
    fn photos_skip_music_folders_and_covers() {
        let d = tempfile::tempdir().unwrap();
        for f in ["album/01.mp3", "album/booklet.jpg", "trip/IMG_1.jpg", "trip/folder.jpg", "trip/2024/IMG_2.png", "top.jpg"] {
            let p = d.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        let audio = vec![stat(&d.path().join("album/01.mp3"))];
        let images: Vec<FileStat> = ["album/booklet.jpg", "trip/IMG_1.jpg", "trip/folder.jpg", "trip/2024/IMG_2.png", "top.jpg"].iter().map(|f| stat(&d.path().join(f))).collect();
        let photos = photo_files(images, &audio);
        let names: Vec<_> = photos.iter().map(|(p, _, _)| p.strip_prefix(d.path()).unwrap().to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(names, vec!["trip/IMG_1.jpg", "trip/2024/IMG_2.png", "top.jpg"]);

        let lib = photo_library(d.path(), &photos);
        assert_eq!(lib.photos.len(), 3);
        let trip = lib.albums.iter().find(|a| a.name == "trip").unwrap();
        let y2024 = lib.albums.iter().find(|a| a.name == "2024").unwrap();
        assert_eq!(trip.photo_ids.len(), 1);
        assert_eq!(trip.parent, None);
        assert_eq!(y2024.parent.as_deref(), Some(trip.id.as_str()));
        assert_eq!(lib.albums.len(), 2, "直下の写真はアルバムに入らない");
    }

    #[test]
    fn known_videos_use_names_until_read() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("Show S01E02.mkv");
        std::fs::write(&p, b"not a video").unwrap();
        let files = vec![stat(&p)];
        let cache = d.path().join("cache.json");
        let (list, todo) = known_videos(d.path(), &files, Some(&cache));
        assert_eq!(todo, vec![0]);
        assert_eq!((list[0].kind, list[0].show.as_str(), list[0].episode), (VideoKind::TvShow, "Show", 2));
        assert!(list[0].id.starts_with(ID_PREFIX));
        // ffmpeg が無く読めなければ覚えない (ffmpeg を入れたあとに読み直す)
        let read = read_videos(d.path(), &files, &todo, Some(&cache), None, 2, |_| {});
        assert_eq!(read.len(), 1);
        assert_eq!(known_videos(d.path(), &files, Some(&cache)).1, vec![0]);
    }
}
