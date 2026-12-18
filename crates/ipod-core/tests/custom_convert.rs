//! 変換先の MP3 VBR とカスタムの変換先 (配布リポジトリの Issue #38)。ffmpeg がある環境だけで確かめる

use std::path::{Path, PathBuf};

use ipod_core::domain::audio::{ConvertTarget, CustomFormat, CustomTarget};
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

fn flac(ffmpeg: &Path, path: &Path, title: &str, rate: u32) -> bool {
    std::process::Command::new(ffmpeg)
        .args(["-nostdin", "-loglevel", "error", "-y", "-f", "lavfi", "-i", &format!("anoisesrc=d=3:c=pink:r={rate}")])
        .args(["-ac", "2", "-c:a", "flac", "-metadata", &format!("title={title}"), "-metadata", "artist=A", "-metadata", "album=B"])
        .arg(path)
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn mp3_vbr_and_custom_targets() {
    let Some(ffmpeg) = which_ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut cases: Vec<(ConvertTarget, &str, &str)> = vec![
        (ConvertTarget::Mp3Vbr { quality: 0 }, "mp3", "MPEG audio file"),
        (ConvertTarget::Custom(CustomTarget::new(CustomFormat::Mp3, "-c:a libmp3lame -q:a 2", 0).unwrap()), "mp3", "MPEG audio file"),
        // コーデックを書かなければ形式の既定 (AAC)。96kHz の曲は 48kHz に落とす
        (ConvertTarget::Custom(CustomTarget::new(CustomFormat::Aac, "-b:a 128k", 0).unwrap()), "m4a", "AAC audio file"),
        (ConvertTarget::Custom(CustomTarget::new(CustomFormat::Alac, "", 0).unwrap()), "m4a", "Apple Lossless audio file"),
    ];
    for (i, (target, ext, desc)) in cases.drain(..).enumerate() {
        let src = dir.path().join(format!("s{i}.flac"));
        if !flac(&ffmpeg, &src, &format!("Song {i}"), 96000) {
            return;
        }
        let root = dir.path().join(format!("ipod{i}"));
        fake_ipod(&root);
        let mut lib = Library::open(&root, Mode::Ipod, None).unwrap();
        let opts = AddOptions { auto_reading: false, artwork: false, lossless_to: target.clone(), ..Default::default() };
        lib.add_file(&src, Some(&ffmpeg), &opts).unwrap();
        lib.save().unwrap();
        let db = ITunesDb::parse(&std::fs::read(root.join("iPod_Control/iTunes/iTunesDB")).unwrap()).unwrap();
        let t = &db.tracks[0];
        let path = t.ipod_path().unwrap();
        assert!(path.ends_with(&format!(".{ext}")), "{target:?}: {path}");
        assert_eq!(t.string(6), Some(desc), "{target:?}");
        assert_eq!(t.string(1), Some(format!("Song {i}").as_str()), "タグを写す");
        assert!(t.samplerate() <= 48000, "{target:?}: {}", t.samplerate());
        assert!(t.bitrate() > 0);
    }
}
