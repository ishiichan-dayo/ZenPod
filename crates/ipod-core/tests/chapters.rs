//! 章付きの M4B を送ると、iPod のデータベースに章の一覧が入る (配布リポジトリの Issue #34)。ffmpeg がある環境だけで確かめる

use std::path::{Path, PathBuf};
use std::process::Command;

use ipod_core::domain::audio::MediaKind;
use ipod_core::domain::track::AddOptions;
use ipod_core::ipod::itunesdb::ITunesDb;
use ipod_core::library::{Library, Mode};
use ipod_core::domain::track::TagEdit;
use ipod_core::media::{self, chapters::read_chapters};

fn which_ffmpeg() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join("ffmpeg")).find(|f| f.is_file())
}

/// 3 章 (0 秒・4.5 秒・9 秒) の 12 秒の本
fn book(ffmpeg: &Path, dir: &Path, name: &str, codec: &str) -> PathBuf {
    let meta = dir.join("chapters.txt");
    std::fs::write(
        &meta,
        ";FFMETADATA1\ntitle=本の題名\nartist=作者\nalbum=本の題名\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=4500\ntitle=Opening Credits\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=4500\nEND=9000\ntitle=第 1 章 𠮷\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=9000\nEND=12000\ntitle=Chapter Two\n",
    )
    .unwrap();
    let out = dir.join(name);
    let ok = Command::new(ffmpeg)
        .args(["-nostdin", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "sine=440:d=12", "-i"])
        .arg(&meta)
        .args(["-map", "0:a", "-map_metadata", "1", "-map_chapters", "1", "-c:a", codec])
        .arg(&out)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    out
}

fn expected() -> Vec<(u32, String)> {
    [(0, "Opening Credits"), (4500, "第 1 章 𠮷"), (9000, "Chapter Two")].map(|(t, s)| (t, s.to_string())).to_vec()
}

/// `kind` の箱の名前を書き換えて、無いことにする
fn hide(path: &Path, kind: &[u8; 4]) {
    let mut b = std::fs::read(path).unwrap();
    let at = b.windows(4).rposition(|w| w == kind).unwrap();
    b[at..at + 4].copy_from_slice(b"skip");
    std::fs::write(path, b).unwrap();
}

#[test]
fn reads_quicktime_and_nero() {
    let Some(ffmpeg) = which_ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let src = book(&ffmpeg, dir.path(), "a.m4b", "aac");
    assert_eq!(read_chapters(&src, 12_000), expected());
    // 長さより後ろの章は除き、残りが 1 つなら章なしにする
    assert_eq!(read_chapters(&src, 9000), expected()[..2]);
    assert!(read_chapters(&src, 4000).is_empty());

    let nero = dir.path().join("nero.m4b");
    std::fs::copy(&src, &nero).unwrap();
    hide(&nero, b"tref");
    assert_eq!(read_chapters(&nero, 12_000), expected(), "Nero の章");
    hide(&nero, b"chpl");
    assert!(read_chapters(&nero, 12_000).is_empty());

    let qt = dir.path().join("qt.m4b");
    std::fs::copy(&src, &qt).unwrap();
    hide(&qt, b"chpl");
    assert_eq!(read_chapters(&qt, 12_000), expected(), "QuickTime の章");
}

/// 途中で切れた・壊れたファイルでも落ちない
#[test]
fn broken_files() {
    let Some(ffmpeg) = which_ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let good = std::fs::read(book(&ffmpeg, dir.path(), "a.m4b", "aac")).unwrap();
    let moov = good.windows(4).rposition(|w| w == b"moov").unwrap();
    let p = dir.path().join("b.m4b");
    for at in (moov + 4..good.len()).step_by(7) {
        for v in [0x00, 0x01, 0x7F, 0xFF] {
            let mut b = good.clone();
            b[at] = v;
            std::fs::write(&p, &b).unwrap();
            let _ = read_chapters(&p, 12_000);
        }
    }
}

#[test]
fn transfer_writes_chapters() {
    let Some(ffmpeg) = which_ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let ipod = dir.path().join("ipod");
    for d in ["iTunes", "Device", "Music/F00"] {
        std::fs::create_dir_all(ipod.join("iPod_Control").join(d)).unwrap();
    }
    std::fs::write(ipod.join("iPod_Control/Device/SysInfo"), "ModelNumStr: xA002\n").unwrap();
    let mut lib = Library::open(&ipod, Mode::Ipod, None).unwrap();
    let opts = AddOptions { skip_duplicates: false, ..Default::default() };
    let db = |ipod: &Path| ITunesDb::parse(&std::fs::read(ipod.join("iPod_Control/iTunes/iTunesDB")).unwrap()).unwrap();

    lib.add_file(&book(&ffmpeg, dir.path(), "a.m4b", "aac"), Some(&ffmpeg), &opts).unwrap();
    // ALAC でも同じ
    lib.add_file(&book(&ffmpeg, dir.path(), "b.m4a", "alac"), Some(&ffmpeg), &opts).unwrap();
    lib.save().unwrap();
    let saved = db(&ipod);
    assert_eq!(saved.tracks.len(), 2);
    let mut want = expected();
    want[0].0 = 1; // iPod の書き方では、先頭の章の始まりは 1
    for t in &saved.tracks {
        assert_eq!(t.title(), Some("本の題名"));
        assert_eq!(t.chapters(), want);
    }
    assert_eq!(saved.tracks[0].kind(), MediaKind::Audiobook);
    // 開き直して保存しても残る
    drop(lib);
    let mut lib = Library::open(&ipod, Mode::Ipod, None).unwrap();
    lib.save().unwrap();
    assert_eq!(db(&ipod).tracks[0].chapters(), want);
}

fn atom(name: &[u8], body: &[u8]) -> Vec<u8> {
    let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    b.extend_from_slice(name);
    b.extend_from_slice(body);
    b
}

/// 値を並べた項目 (data の箱を値の数だけ持つ)
fn item(name: &[u8], values: &[&str]) -> Vec<u8> {
    let data: Vec<u8> = values.iter().flat_map(|v| atom(b"data", &[&[0, 0, 0, 1, 0, 0, 0, 0], v.as_bytes()].concat())).collect();
    atom(name, &data)
}

/// 箱の並びを `path` の順にたどり、一番奥の箱の中身を `ilst` に替える (moov は mdat の後ろなので、大きさが変わってもよい)
fn replace_ilst(b: &[u8], path: &[&[u8; 4]], ilst: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 8 <= b.len() {
        let size = u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        let (name, body) = (&b[at + 4..at + 8], &b[at + 8..at + size]);
        if name != path[0] {
            out.extend_from_slice(&b[at..at + size]);
        } else if path.len() == 1 {
            out.extend(atom(name, ilst));
        } else {
            // meta は版と印の 4 バイトの後に子の箱が続く
            let skip = if name == b"meta" { 4 } else { 0 };
            out.extend(atom(name, &[&body[..skip], &replace_ilst(&body[skip..], &path[1..], ilst)].concat()));
        }
        at += size;
    }
    out
}

/// 題名の項目に章の名前も全部入った M4B で、本の題名を使う (#34 の続き。報告者のファイルの詳細情報と同じ並び)
#[test]
fn title_among_chapter_names() {
    let Some(ffmpeg) = which_ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let nam = b"\xa9nam";
    let cmt = b"\xa9cmt";
    let base = std::fs::read(book(&ffmpeg, dir.path(), "a.m4b", "aac")).unwrap();
    let make = |name: &str, first: &[&str], comment: &[&str]| {
        let ilst = [
            item(nam, first),
            item(cmt, comment),
            item(nam, &["第 1 章 𠮷"]),
            item(cmt, &["第 1 章 𠮷"]),
            item(nam, &["Chapter Two"]),
            item(cmt, &["Chapter Two"]),
            item(b"\xa9ART", &["作者"]),
            item(b"\xa9alb", &["本の題名 (Unabridged)"]),
        ]
        .concat();
        let p = dir.path().join(name);
        std::fs::write(&p, replace_ilst(&base, &[b"moov", b"udta", b"meta", b"ilst"], &ilst)).unwrap();
        p
    };
    let p = make("many.m4b", &["Opening Credits", "本の題名"], &["Opening Credits", "Opening Credits", "本の説明"]);
    assert_eq!(read_chapters(&p, 12_000), expected());
    for info in [media::read_info(&p).unwrap(), media::fastread::read_info(&p).unwrap()] {
        assert_eq!(info.title.as_deref(), Some("本の題名"));
        assert_eq!(info.comment.as_deref(), Some("本の説明"));
    }
    // 題名を直せば、直した題名になる
    media::write_tags(&p, &TagEdit { title: Some("直した題名".into()), ..Default::default() }).unwrap();
    assert_eq!(media::read_info(&p).unwrap().title.as_deref(), Some("直した題名"));
    // 章の名前しか無ければ先頭のまま
    let p = make("only.m4b", &["Opening Credits"], &["Opening Credits"]);
    assert_eq!(media::read_info(&p).unwrap().title.as_deref(), Some("Opening Credits"));
}
