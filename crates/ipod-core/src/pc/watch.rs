//! PC の音楽フォルダの監視。曲が増えた・消えた・変わったら知らせる (何が変わったかは `folder::scan` で調べる)。
//!
//! ネットワーク上のフォルダは、共有の相手によっては知らせが来ない。Linux では来ないので監視しない

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify::event::ModifyKind;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::media;

/// 変化が続いている間 (コピー中など) は待ち、これだけ静かになったら知らせる
const QUIET: Duration = Duration::from_millis(1000);
/// 変化が続いていても、これだけたったら一度知らせる
const MAX_WAIT: Duration = Duration::from_secs(5);

/// 監視しているフォルダ → その実体の場所 (macOS はリンクをたどった場所で知らせてくる)
type Roots = Arc<Mutex<HashMap<PathBuf, PathBuf>>>;

pub struct FolderWatcher {
    watcher: Mutex<Option<RecommendedWatcher>>,
    roots: Roots,
}

impl FolderWatcher {
    /// `ignore` の中の変化は知らせない (アプリのキャッシュ。読み込むたびに書くので、知らせると止まらなくなる)
    pub fn new(ignore: Option<PathBuf>, on_change: impl Fn(&Path) + Send + 'static) -> Self {
        let roots = Roots::default();
        let (tx, rx) = channel();
        let watcher = notify::recommended_watcher(move |e| {
            let _ = tx.send(e);
        })
        // tr: 訳さない (ログ)
        .inspect_err(|e| log::warn!("フォルダの監視を始められませんでした: {e}"))
        .ok();
        let known = roots.clone();
        std::thread::spawn(move || debounce(&rx, &known, ignore.as_deref(), on_change));
        FolderWatcher { watcher: Mutex::new(watcher), roots }
    }

    /// 監視を始める (しているなら何もしない)。できなくても、手で読み直せば使えるのでエラーにしない
    pub fn watch(&self, root: &Path) {
        let mut watcher = self.watcher.lock().unwrap();
        let Some(w) = watcher.as_mut() else { return };
        if self.roots.lock().unwrap().contains_key(root) || (cfg!(target_os = "linux") && super::netfs::is_network_path(root)) {
            return;
        }
        match w.watch(root, RecursiveMode::Recursive) {
            Ok(()) => {
                let real = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
                self.roots.lock().unwrap().insert(root.to_path_buf(), real);
            }
            Err(e) => {
                log::warn!("フォルダを監視できません: {}: {e}", root.display());
                let _ = w.unwatch(root);
            }
        }
    }

    /// 監視をやめる (登録を外した・フォルダが無くなった)
    pub fn unwatch(&self, root: &Path) {
        let mut watcher = self.watcher.lock().unwrap();
        if self.roots.lock().unwrap().remove(root).is_some()
            && let Some(w) = watcher.as_mut()
        {
            let _ = w.unwatch(root);
        }
    }
}

/// 変化をフォルダごとにまとめて知らせる
fn debounce(rx: &Receiver<notify::Result<Event>>, roots: &Roots, ignore: Option<&Path>, on_change: impl Fn(&Path)) {
    // フォルダ → (最初の変化, 最後の変化)
    let mut pending: HashMap<PathBuf, (Instant, Instant)> = HashMap::new();
    let due = |&(first, last): &(Instant, Instant)| (last + QUIET).min(first + MAX_WAIT);
    loop {
        let event = match pending.values().map(due).min() {
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
        };
        let now = Instant::now();
        match event {
            Ok(Ok(e)) => {
                for (root, real) in roots.lock().unwrap().iter() {
                    if affects(&e, root, ignore) || (real != root && affects(&e, real, ignore)) {
                        pending.entry(root.clone()).or_insert((now, now)).1 = now;
                    }
                }
            }
            Ok(Err(e)) => log::warn!("フォルダの監視のエラー: {e}"),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        pending.retain(|root, times| {
            let wait = due(times) > now;
            if !wait {
                on_change(root);
            }
            wait
        });
    }
}

/// `root` の中の一覧に関わる変化か
fn affects(e: &Event, root: &Path, ignore: Option<&Path>) -> bool {
    // 変化が多すぎて取りこぼした
    if e.need_rescan() {
        return e.paths.is_empty() || e.paths.iter().any(|p| p.starts_with(root) || root.starts_with(p));
    }
    // 読んだだけ (自分の読み込みも)
    if matches!(e.kind, EventKind::Access(_)) {
        return false;
    }
    // フォルダの更新日時は中のファイルのたびに変わるので、中身の変化では音声などのファイルだけを見る
    let content_only = matches!(e.kind, EventKind::Modify(ref m) if !matches!(m, ModifyKind::Name(_)));
    e.paths.iter().any(|p| {
        let Ok(inside) = p.strip_prefix(root) else { return false };
        if ignore.is_some_and(|i| p.starts_with(i)) || inside.iter().any(|c| c.to_string_lossy().starts_with('.')) {
            return false;
        }
        media::is_audio_file(p)
            || media::video::has_video_ext(p)
            || media::photo::is_photo_file(p)
            // フォルダごと増えた・消えた・名前が変わった (消えたものはフォルダだったか分からない)
            || (!content_only && !p.is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, CreateKind, DataChange, RemoveKind};
    use std::fs;

    #[test]
    fn only_media_and_folder_changes_count() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("Album")).unwrap();
        fs::write(root.join("note.txt"), "x").unwrap();
        let hit = |kind: EventKind, p: &str| affects(&Event::new(kind).add_path(root.join(p)), root, Some(&root.join("cache")));
        let create = EventKind::Create(CreateKind::Any);
        let modify = EventKind::Modify(ModifyKind::Data(DataChange::Any));
        assert!(hit(create, "a.mp3") && hit(modify, "a.mp3") && hit(create, "Album"));
        assert!(hit(EventKind::Remove(RemoveKind::Any), "Gone"));
        assert!(!hit(modify, "Album") && !hit(create, "note.txt"));
        assert!(!hit(EventKind::Access(AccessKind::Any), "a.mp3"));
        assert!(!hit(create, "._a.mp3") && !hit(create, ".Trash/a.mp3") && !hit(create, "cache/a.mp3"));
        assert!(!affects(&Event::new(create).add_path("/elsewhere/a.mp3".into()), root, None));
    }

    #[test]
    fn reports_a_burst_once_and_stops_after_unwatch() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let (tx, rx) = channel();
        let w = FolderWatcher::new(None, move |p| tx.send(p.to_path_buf()).unwrap());
        w.watch(&root);
        fs::create_dir(root.join("Album")).unwrap();
        for i in 0..5 {
            fs::write(root.join(format!("{i}.mp3")), "x").unwrap();
        }
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), root);
        assert!(rx.recv_timeout(QUIET * 2).is_err());
        // あとからできたフォルダの中も
        fs::write(root.join("Album/new.mp3"), "x").unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), root);
        w.unwatch(&root);
        fs::write(root.join("late.mp3"), "x").unwrap();
        assert!(rx.recv_timeout(QUIET * 2).is_err());
    }
}
