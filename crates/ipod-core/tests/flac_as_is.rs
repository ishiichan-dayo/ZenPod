//! iPod OS で FLAC を変換せずに送る (配布リポジトリの Issue #37。RepriseOS の FLAC の拡張など、FLAC を再生できる
//! ファームウェア向け)。書き方は RepriseOS/extensions の codec の README の「For sync tools」に合わせる:
//! 置き場所は `.flac` のまま、filetype は "FLAC"、大きさ・長さ・ビットレート・周波数はファイルのまま、
//! 周波数は 0x88 の float、0x3C (16.16) は 65535 Hz を超えると 0。設定がオフなら今までどおり ALAC にする。
//! ffmpeg がある環境だけで確かめる

use std::path::{Path, PathBuf};

use ipod_core::domain::track::AddOptions;
use ipod_core::ipod::itunesdb::ITunesDb;
use ipod_core::library::{Library, Mode};

fn which_ffmpeg() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join("ffmpeg")).find(|f| f.is_file())
}

fn fake_ipod(dir: &Path) {
    std::fs::create_dir_all(dir.join("iPod_Control/iTunes")).unwrap();
    std::fs::create_dir_all(dir.join("iPod_Control/Device")).unwrap();
    std::fs::create_dir_all(dir.join("iPod_Control/Music/F00")).unwrap();
    std::fs::write(dir.join("iPod_Control/Device/SysInfo"), "ModelNumStr: xA002\n").unwrap();
}

fn flac(ffmpeg: &Path, path: &Path, title: &str, rate: u32, fmt: &str) -> bool {
    std::process::Command::new(ffmpeg)
        .args(["-nostdin", "-loglevel", "error", "-y", "-f", "lavfi", "-i", &format!("sine=frequency=440:duration=2:sample_rate={rate}")])
        .args(["-ac", "2", "-sample_fmt", fmt, "-c:a", "flac"])
        .args(["-metadata", &format!("title={title}"), "-metadata", "artist=アーティスト", "-metadata", "album=アルバム"])
        .arg(path)
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn flac_as_is_on_ipod_os() {
    let Some(ffmpeg) = which_ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("pc");
    std::fs::create_dir_all(&src).unwrap();
    let (cd, hires) = (src.join("cd.flac"), src.join("hires.flac"));
    if !flac(&ffmpeg, &cd, "CD", 44100, "s16") || !flac(&ffmpeg, &hires, "Hi-Res", 96000, "s32") {
        return;
    }

    // オン: .flac のまま置き、filetype は FLAC
    let root = dir.path().join("on");
    fake_ipod(&root);
    let mut lib = Library::open(&root, Mode::Ipod, None).unwrap();
    let opts = AddOptions { auto_reading: false, artwork: false, flac_as_is: true, ..Default::default() };
    assert!(lib.keeps_flac(&cd, &opts));
    assert!(lib.conversion_plan(&cd, &opts).unwrap().is_none(), "先に変換しない");
    for f in [&cd, &hires] {
        lib.add_file(f, Some(&ffmpeg), &opts).unwrap();
    }
    lib.save().unwrap();
    let db = ITunesDb::parse(&std::fs::read(root.join("iPod_Control/iTunes/iTunesDB")).unwrap()).unwrap();
    assert_eq!(db.tracks.len(), 2);
    for (t, (src, rate)) in db.tracks.iter().zip([(&cd, 44100u32), (&hires, 96000)]) {
        let path = t.ipod_path().unwrap();
        assert!(path.ends_with(".flac"), "{path}");
        let file = root.join(path.trim_start_matches(':').replace(':', "/"));
        assert_eq!(std::fs::read(&file).unwrap(), std::fs::read(src).unwrap(), "ファイルはそのまま");
        assert_eq!(&t.filetype_marker().to_be_bytes(), b"FLAC");
        assert_eq!(t.string(6), Some("FLAC audio file"));
        assert_eq!(t.size() as u64, std::fs::metadata(src).unwrap().len());
        assert!((1900..=2100).contains(&t.length_ms()), "{}", t.length_ms());
        assert!(t.bitrate() > 0);
        assert_eq!(t.samplerate(), rate, "96kHz は 0x88 の float から読む (`set_samplerate` のテスト)");
    }

    // 「変換して転送」の形式を選んだとき・オフのときは、今までどおり変換する
    let all = AddOptions { convert_all_to: Some(ipod_core::domain::audio::ConvertTarget::Aac { kbps: 256 }), ..opts.clone() };
    assert!(!lib.keeps_flac(&cd, &all));
    let root = dir.path().join("off");
    fake_ipod(&root);
    let mut lib = Library::open(&root, Mode::Ipod, None).unwrap();
    let off = AddOptions { flac_as_is: false, ..opts };
    assert!(!lib.keeps_flac(&cd, &off));
    lib.add_file(&cd, Some(&ffmpeg), &off).unwrap();
    lib.save().unwrap();
    let db = ITunesDb::parse(&std::fs::read(root.join("iPod_Control/iTunes/iTunesDB")).unwrap()).unwrap();
    assert!(db.tracks[0].ipod_path().unwrap().ends_with(".m4a"));
}
