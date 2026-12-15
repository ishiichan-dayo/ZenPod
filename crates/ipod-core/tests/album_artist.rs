//! 転送時の設定「アルバムアーティストをアーティストに変換する」。
//! アルバムアーティストのタグがある曲は、iPod に置くコピーのアーティストをアルバムアーティストにして、
//! アルバムアーティストのタグを消す。PC の元のファイルは変えない。iPod OS と Rockbox の両方

use std::path::{Path, PathBuf};

use ipod_core::domain::track::{AddOptions, AddOutcome, TagEdit};
use ipod_core::library::{Library, Mode};
use ipod_core::media;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/audio").join(name)
}

fn fake_ipod(dir: &Path, rockbox: bool) {
    std::fs::create_dir_all(dir.join("iPod_Control/iTunes")).unwrap();
    std::fs::create_dir_all(dir.join("iPod_Control/Device")).unwrap();
    std::fs::create_dir_all(dir.join("iPod_Control/Music/F00")).unwrap();
    std::fs::write(dir.join("iPod_Control/Device/SysInfo"), "ModelNumStr: xA002\n").unwrap();
    if rockbox {
        std::fs::create_dir_all(dir.join(".rockbox")).unwrap();
    }
}

#[test]
fn converts_album_artist_to_artist_on_transfer() {
    let base = std::env::temp_dir().join(format!("zenpod-album-artist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let src = base.join("song.mp3");
    std::fs::copy(fixture("plain.mp3"), &src).unwrap();
    media::write_tags(
        &src,
        &TagEdit {
            title: Some("Song".into()),
            artist: Some("Track Artist".into()),
            album: Some("Album".into()),
            album_artist: Some("Album Artist".into()),
            sort_artist: Some("Track Sort".into()),
            sort_album_artist: Some("Album Sort".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let original = media::read_info(&src).unwrap();
    assert_eq!(
        (original.artist.as_deref(), original.album_artist.as_deref()),
        (Some("Track Artist"), Some("Album Artist"))
    );

    for (mode, rockbox) in [(Mode::Ipod, false), (Mode::Rockbox, true)] {
        // 変換する
        let root = base.join(format!("on-{rockbox}"));
        fake_ipod(&root, rockbox);
        let mut lib = Library::open(&root, mode, None).unwrap();
        let opts = AddOptions { auto_reading: false, artwork: false, album_artist_to_artist: true, ..Default::default() };
        let AddOutcome::Added { track, .. } = lib.add_file(&src, None, &opts).unwrap() else {
            panic!("added ({mode:?})");
        };
        assert_eq!((track.artist.as_str(), track.album_artist.as_str()), ("Album Artist", ""), "{mode:?}");
        assert_eq!((track.sort_artist.as_str(), track.sort_album_artist.as_str()), ("Album Sort", ""), "{mode:?}");

        // iPod の中のコピーのタグも変換されている
        let dest = lib.track_file(track.id.parse().unwrap()).unwrap();
        let got = media::read_info(&dest).unwrap();
        assert_eq!(got.artist.as_deref(), Some("Album Artist"), "{mode:?}");
        assert_eq!(got.album_artist, None, "{mode:?}");
        assert_eq!(got.sort_artist.as_deref(), Some("Album Sort"), "{mode:?}");
        assert_eq!(got.sort_album_artist, None, "{mode:?}");

        // PC の元のファイルは変えない
        let after = media::read_info(&src).unwrap();
        assert_eq!(
            (after.artist.as_deref(), after.album_artist.as_deref(), after.sort_artist.as_deref(), after.sort_album_artist.as_deref()),
            (Some("Track Artist"), Some("Album Artist"), Some("Track Sort"), Some("Album Sort"))
        );

        // 同じ曲を送り直すと、変換した後の値で重複と分かる
        let again = lib.add_file(&src, None, &opts).unwrap();
        assert!(matches!(again, AddOutcome::Duplicate { .. }), "{mode:?}");

        // 設定がオフなら変換しない
        let root = base.join(format!("off-{rockbox}"));
        fake_ipod(&root, rockbox);
        let mut lib = Library::open(&root, mode, None).unwrap();
        let opts = AddOptions { auto_reading: false, artwork: false, ..Default::default() };
        let AddOutcome::Added { track, .. } = lib.add_file(&src, None, &opts).unwrap() else {
            panic!("added ({mode:?})");
        };
        assert_eq!((track.artist.as_str(), track.album_artist.as_str()), ("Track Artist", "Album Artist"), "{mode:?}");
    }
    let _ = std::fs::remove_dir_all(&base);
}
