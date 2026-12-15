//! 転送時の設定「アルバムアーティストをアーティストに変換する」。
//! アルバムアーティストのタグがある曲は、iPod に置くコピーのアーティストをアルバムアーティストにして、
//! アルバムアーティストのタグを消す。PC の元のファイルは変えない。iPod OS と Rockbox の両方

use std::path::{Path, PathBuf};

use ipod_core::domain::track::{AddOptions, AddOutcome, TagEdit};
use ipod_core::library::{Library, Mode};
use ipod_core::media::{self, MediaInfo};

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
        assert_eq!((track.title.as_str(), track.sort_artist.as_str(), track.sort_album_artist.as_str()), ("Song (feat. Track Artist)", "Album Sort", ""), "{mode:?}");

        // iPod の中のコピーのタグも変換されている
        let dest = lib.track_file(track.id.parse().unwrap()).unwrap();
        let got = media::read_info(&dest).unwrap();
        assert_eq!(got.title.as_deref(), Some("Song (feat. Track Artist)"), "{mode:?}");
        assert_eq!(got.artist.as_deref(), Some("Album Artist"), "{mode:?}");
        assert_eq!(got.album_artist, None, "{mode:?}");
        assert_eq!(got.sort_artist.as_deref(), Some("Album Sort"), "{mode:?}");
        assert_eq!(got.sort_album_artist, None, "{mode:?}");

        // PC の元のファイルは変えない
        let after = media::read_info(&src).unwrap();
        assert_eq!(
            (after.title.as_deref(), after.artist.as_deref(), after.album_artist.as_deref(), after.sort_artist.as_deref(), after.sort_album_artist.as_deref()),
            (Some("Song"), Some("Track Artist"), Some("Album Artist"), Some("Track Sort"), Some("Album Sort"))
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
        assert_eq!(track.title, "Song", "{mode:?}");

        // 変換しないで入れた古い曲 (元のタグのまま) も、変換する設定で送り直すと重複と分かる
        let mut conv_opts = AddOptions { auto_reading: false, artwork: false, album_artist_to_artist: true, ..Default::default() };
        conv_opts.skip_duplicates = true;
        let again = lib.add_file(&src, None, &conv_opts).unwrap();
        assert!(matches!(again, AddOutcome::Duplicate { .. }), "legacy tags ({mode:?})");

        // 既存の iPod にある曲名が「feat. A & B」で、変換後の曲名が「feat. A, B」でも同じ曲と分かる
        let root = base.join(format!("amp-{rockbox}"));
        fake_ipod(&root, rockbox);
        let mut lib = Library::open(&root, mode, None).unwrap();
        let old = base.join(format!("old-{rockbox}.mp3"));
        std::fs::copy(fixture("plain.mp3"), &old).unwrap();
        media::write_tags(
            &old,
            &TagEdit {
                title: Some("Day One (feat. Guest One & Guest Two)".into()),
                artist: Some("Band Leader".into()),
                album: Some("Album".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let plain = AddOptions { auto_reading: false, artwork: false, ..Default::default() };
        let AddOutcome::Added { .. } = lib.add_file(&old, None, &plain).unwrap() else {
            panic!("added old ({mode:?})");
        };
        let fresh = base.join(format!("fresh-{rockbox}.mp3"));
        std::fs::copy(fixture("plain.mp3"), &fresh).unwrap();
        media::write_tags(
            &fresh,
            &TagEdit {
                title: Some("Day One".into()),
                artist: Some("Band Leader feat. Guest One & Guest Two".into()),
                album: Some("Album".into()),
                album_artist: Some("Band Leader".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let dup = lib.add_file(&fresh, None, &conv_opts).unwrap();
        assert!(matches!(dup, AddOutcome::Duplicate { .. }), "feat separator ({mode:?})");
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// 元のアーティストの書き方のゆれを、曲名の (feat. ...) にまとめる
#[test]
fn album_artist_feat_heuristics() {
    let convert = |title: &str, artist: &str, aa: &str| -> MediaInfo {
        let mut info = MediaInfo {
            title: Some(title.into()),
            artist: (!artist.is_empty()).then(|| artist.into()),
            album_artist: Some(aa.into()),
            ..Default::default()
        };
        let c = media::convert_album_artist(&mut info);
        assert!(c.converted);
        assert_eq!(info.artist.as_deref(), Some(aa));
        assert_eq!(info.album_artist, None);
        info
    };
    let cases = [
        // 区切りのゆれ
        ("Song", "ABC, DEF", "Album Artist", "Song (feat. ABC, DEF)"),
        ("Song", "ABC; DEF", "Album Artist", "Song (feat. ABC, DEF)"),
        ("Song", "ABC & DEF", "Album Artist", "Song (feat. ABC, DEF)"),
        // feat の書き方のゆれ (アルバムアーティストと同じ名前は feat から除く)
        ("Song", "ABC feat. DEF", "ABC", "Song (feat. DEF)"),
        ("Song", "ABC ft. DEF", "ABC", "Song (feat. DEF)"),
        ("Song", "ABC featuring DEF", "ABC", "Song (feat. DEF)"),
        ("Song", "ABC avec DEF", "ABC", "Song (feat. DEF)"),
        ("Day One", "Band Leader feat. Guest One & Guest Two", "Band Leader", "Day One (feat. Guest One, Guest Two)"),
        // 曲名に既に feat があれば足して重複を除く
        ("Song (feat. DEF)", "ABC, DEF, GHI", "ABC", "Song (feat. DEF, GHI)"),
        ("Song [ft. DEF]", "GHI", "Album", "Song (feat. DEF, GHI)"),
        // 大文字小文字が違うだけの重複も除く
        ("Song (feat. def)", "DEF", "Album", "Song (feat. def)"),
        // アルバムアーティストが一覧の真ん中にあっても取り除く
        ("Song", "ABC, Album, DEF", "Album", "Song (feat. ABC, DEF)"),
        ("Song", "ABC; Album; DEF", "Album", "Song (feat. ABC, DEF)"),
        ("Song", "ABC & Album & DEF", "Album", "Song (feat. ABC, DEF)"),
        ("Song", "ABC / Album / DEF", "Album", "Song (feat. ABC, DEF)"),
        ("Song", "ABC feat. Album, DEF", "Album", "Song (feat. ABC, DEF)"),
        // アルバムアーティストの & は 1 つの名前として扱う (一覧の真ん中でも)
        ("Song", "Singer & Partner & Guest Artist", "Singer & Partner", "Song (feat. Guest Artist)"),
        ("Song", "ABC & Singer & Partner & DEF", "Singer & Partner", "Song (feat. ABC, DEF)"),
        ("Song", "Singer & Partner feat. Guest Artist", "Singer & Partner", "Song (feat. Guest Artist)"),
        ("Song", "Artist One, Artist Two & Artist Three, Guest Artist", "Artist One, Artist Two & Artist Three", "Song (feat. Guest Artist)"),
        // 元のアーティストがアルバムアーティストだけなら feat は付けない
        ("Song", "ABC", "ABC", "Song"),
        ("Song", "Singer & Partner", "Singer & Partner", "Song"),
        // アルバムアーティストが無い・元のアーティストが無い
        ("Song", "", "Album Artist", "Song"),
    ];
    for (title, artist, aa, want) in cases {
        let info = convert(title, artist, aa);
        assert_eq!(info.title.as_deref(), Some(want), "{title} / {artist} / {aa}");
    }
    let mut info = MediaInfo { title: Some("Song".into()), artist: Some("ABC".into()), ..Default::default() };
    assert!(!media::album_artist_to_artist(&mut info));
    assert_eq!((info.title.as_deref(), info.artist.as_deref()), (Some("Song"), Some("ABC")));
}
