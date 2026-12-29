//! 転送時の設定「アルバムアーティストをアーティストに変換する」。
//! アルバムアーティストのタグがある曲は、iPod に置くコピーのアーティストをアルバムアーティストにして、
//! アルバムアーティストのタグを消す。PC の元のファイルは変えない。変換するのは iPod OS だけで、
//! Rockbox とコンピレーションの曲は変換しない。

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
            title: Some("Song Title".into()),
            artist: Some("Guest A".into()),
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
        (Some("Guest A"), Some("Album Artist"))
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
        let dest = lib.track_file(track.id.parse().unwrap()).unwrap();
        let got = media::read_info(&dest).unwrap();
        if mode == Mode::Ipod {
                assert_eq!((track.artist.as_str(), track.album_artist.as_str()), ("Album Artist", ""), "{mode:?}");
                assert_eq!(
                    (track.title.as_str(), track.sort_artist.as_str(), track.sort_album_artist.as_str()),
                    ("Song Title (feat. Guest A)", "Album Sort", ""),
                    "{mode:?}"
                );
                // iPod の中のコピーのタグも変換されている
                assert_eq!(got.title.as_deref(), Some("Song Title (feat. Guest A)"), "{mode:?}");
                assert_eq!(got.artist.as_deref(), Some("Album Artist"), "{mode:?}");
                assert_eq!(got.album_artist, None, "{mode:?}");
                assert_eq!(got.sort_artist.as_deref(), Some("Album Sort"), "{mode:?}");
                assert_eq!(got.sort_album_artist, None, "{mode:?}");
            } else {
                // Rockbox はアルバムアーティストをそのまま扱えるので変換しない
                assert_eq!((track.artist.as_str(), track.album_artist.as_str()), ("Guest A", "Album Artist"), "{mode:?}");
                assert_eq!((track.title.as_str(), track.sort_artist.as_str(), track.sort_album_artist.as_str()), ("Song Title", "Track Sort", "Album Sort"), "{mode:?}");
                assert_eq!(got.title.as_deref(), Some("Song Title"), "{mode:?}");
                assert_eq!(got.artist.as_deref(), Some("Guest A"), "{mode:?}");
                assert_eq!(got.album_artist.as_deref(), Some("Album Artist"), "{mode:?}");
                assert_eq!(got.sort_artist.as_deref(), Some("Track Sort"), "{mode:?}");
                assert_eq!(got.sort_album_artist.as_deref(), Some("Album Sort"), "{mode:?}");
            }

            // PC の元のファイルは変えない
            let after = media::read_info(&src).unwrap();
            assert_eq!(
                (after.title.as_deref(), after.artist.as_deref(), after.album_artist.as_deref(), after.sort_artist.as_deref(), after.sort_album_artist.as_deref()),
                (Some("Song Title"), Some("Guest A"), Some("Album Artist"), Some("Track Sort"), Some("Album Sort"))
            );

            // 同じ曲を送り直すと、変換した後の値で重複と分かる
            let again = lib.add_file(&src, None, &opts).unwrap();
            assert!(matches!(again, AddOutcome::Duplicate { .. }), "{mode:?}");

            // 設定をオフに戻しても、変換して送った曲を同じ曲とみる
            let off = AddOptions { auto_reading: false, artwork: false, ..Default::default() };
            assert!(matches!(lib.add_file(&src, None, &off).unwrap(), AddOutcome::Duplicate { .. }), "{mode:?}");

            // 設定がオフなら変換しない
            let root = base.join(format!("off-{rockbox}"));
            fake_ipod(&root, rockbox);
            let mut lib = Library::open(&root, mode, None).unwrap();
            let opts = AddOptions { auto_reading: false, artwork: false, ..Default::default() };
            let AddOutcome::Added { track, .. } = lib.add_file(&src, None, &opts).unwrap() else {
                panic!("added ({mode:?})");
            };
            assert_eq!((track.artist.as_str(), track.album_artist.as_str()), ("Guest A", "Album Artist"), "{mode:?}");
            assert_eq!(track.title, "Song Title", "{mode:?}");

            // 変換しないで入れた古い曲 (元のタグのまま) も、変換する設定で送り直すと重複と分かる
            let mut conv_opts = AddOptions { auto_reading: false, artwork: false, album_artist_to_artist: true, ..Default::default() };
            conv_opts.skip_duplicates = true;
            let again = lib.add_file(&src, None, &conv_opts).unwrap();
            assert!(matches!(again, AddOutcome::Duplicate { .. }), "legacy tags ({mode:?})");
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
        ("Song Title", "Guest A, Guest B", "Album Artist", "Song Title (feat. Guest A, Guest B)"),
        ("Song Title", "Guest A; Guest B", "Album Artist", "Song Title (feat. Guest A; Guest B)"),
        ("Song Title", "Guest A & Guest B", "Album Artist", "Song Title (feat. Guest A & Guest B)"),
        // feat の書き方のゆれ (アルバムアーティストと同じ名前は feat から除く)
        ("Song Title", "Album Artist feat. Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        ("Song Title", "Album Artist ft. Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        ("Song Title", "Album Artist featuring Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        ("Song Title", "Album Artist avec Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        // 日本語
        ("Song Title", "Album Artist フィーチャリング Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        ("Song Title", "Album ArtistフューチャリングGuest A", "Album Artist", "Song Title (feat. Guest A)"),
        ("Song Title", "Album Artist F/ Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        // 中国語 (区切りは 、 や &、全角括弧)
        ("Song Title", "Guest A、Guest B", "Album Artist", "Song Title (feat. Guest A、Guest B)"),
        ("Song Title", "Guest A 与 Guest B", "Album Artist", "Song Title (feat. Guest A 与 Guest B)"),
        ("Song Title（feat. Guest A）", "Guest B", "Album Artist", "Song Title（feat. Guest A, Guest B）"),
        // 韓国語
        ("Song Title", "Album Artist 피처링 Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        ("Song Title", "Album Artist 피쳐링 Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        // スペイン語
        ("Song Title", "Album Artist con Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        ("Song Title", "Album Artist con la colaboración de Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        ("Song Title", "Guest A, Guest B y Guest C", "Album Artist", "Song Title (feat. Guest A, Guest B y Guest C)"),
        ("Song Title", "Guest A e Guest B", "Album Artist", "Song Title (feat. Guest A e Guest B)"),
        ("Song Title con Guest A", "Guest B", "Album Artist", "Song Title con Guest A (feat. Guest B)"),
        ("Song Title (con Guest A)", "Guest B", "Album Artist", "Song Title (con Guest A, Guest B)"),
        // フランス語・ポルトガル語・ドイツ語・ロシア語
        ("Song Title", "Album Artist en collaboration avec Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        ("Song Title", "Album Artist com Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        ("Song Title", "Album Artist com a participação de Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        ("Song Title", "Album Artist mit Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        ("Song Title", "Guest A und Guest B", "Album Artist", "Song Title (feat. Guest A und Guest B)"),
        ("Song Title", "Album Artist при участии Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        ("Song Title", "Album Artist совместно с Guest A", "Album Artist", "Song Title (feat. Guest A)"),
        ("Song Title", "Album Artist feat. Guest A & Guest B", "Album Artist", "Song Title (feat. Guest A & Guest B)"),
        // 曲名に既に feat があれば足して重複を除く
        ("Song Title (feat. Guest B)", "Album Artist, Guest B, Guest C", "Album Artist", "Song Title (feat. Guest B, Guest C)"),
        ("Song Title [ft. Guest B]", "Guest C", "Album Artist", "Song Title [ft. Guest B, Guest C]"),
        // 大文字小文字が違うだけの重複も除く
        ("Song Title (feat. guest b)", "Guest B", "Album Artist", "Song Title (feat. guest b)"),
        // 曲名に既にある feat の区切り・括弧は書き換えない
        (
            "Song Title (feat. Guest A & Guest B)",
            "Album Artist feat. Guest A & Guest B",
            "Album Artist",
            "Song Title (feat. Guest A & Guest B)",
        ),
        (
            "Song Title (feat. Guest A & Guest B)",
            "Album Artist feat. Guest A & Guest B & Guest C",
            "Album Artist",
            "Song Title (feat. Guest A & Guest B, Guest C)",
        ),
        // アルバムアーティストが一覧の真ん中にあっても取り除く
        ("Song Title", "Guest A, Album Artist, Guest B", "Album Artist", "Song Title (feat. Guest A, Guest B)"),
        ("Song Title", "Guest A; Album Artist; Guest B", "Album Artist", "Song Title (feat. Guest A; Guest B)"),
        ("Song Title", "Guest A & Album Artist & Guest B", "Album Artist", "Song Title (feat. Guest A & Guest B)"),
        ("Song Title", "Guest A / Album Artist / Guest B", "Album Artist", "Song Title (feat. Guest A / Guest B)"),
        ("Song Title", "Guest A, Album Artist & Guest B", "Album Artist", "Song Title (feat. Guest A & Guest B)"),
        ("Song Title", "Guest A feat. Album Artist, Guest B", "Album Artist", "Song Title (feat. Guest A, Guest B)"),
        // アルバムアーティストの & は 1 つの名前として扱う (一覧の真ん中でも)
        ("Song Title", "Singer & Partner & Guest A", "Singer & Partner", "Song Title (feat. Guest A)"),
        ("Song Title", "Guest A & Singer & Partner & Guest B", "Singer & Partner", "Song Title (feat. Guest A & Guest B)"),
        ("Song Title", "Singer & Partner feat. Guest A", "Singer & Partner", "Song Title (feat. Guest A)"),
        ("Song Title", "Guest A, Singer & Partner, Guest B", "Singer & Partner", "Song Title (feat. Guest A, Guest B)"),
        // 元のアーティストがアルバムアーティストだけなら feat は付けない
        ("Song Title", "Album Artist", "Album Artist", "Song Title"),
        ("Song Title", "Singer & Partner", "Singer & Partner", "Song Title"),
        // with・con・com などで始まる名前や、名前の途中の with は feat とみない
        ("Song Title", "With Confidence", "Album Artist", "Song Title (feat. With Confidence)"),
        ("Song Title", "Com Truise", "Album Artist", "Song Title (feat. Com Truise)"),
        ("Song Title", "Album Artist & Com Truise", "Album Artist", "Song Title (feat. Com Truise)"),
        ("Song Title", "Sleeping with Sirens", "Album Artist", "Song Title (feat. Sleeping with Sirens)"),
        ("Song Title", "With Confidence", "With Confidence", "Song Title"),
        // アルバムアーティストの名前と隣り合うときは feat とみる
        ("Song Title", "Album Artist with Guest A & Guest B", "Album Artist", "Song Title (feat. Guest A & Guest B)"),
        ("Song Title", "Guest A with Album Artist", "Album Artist", "Song Title (feat. Guest A)"),
        ("Song Title", "Guest A, Album Artist with Guest B", "Album Artist", "Song Title (feat. Guest A, Guest B)"),
        // 曲名が無ければ付けない
        ("", "Guest A", "Album Artist", ""),
        // アルバムアーティストが無い・元のアーティストが無い
        ("Song Title", "", "Album Artist", "Song Title"),
    ];
    for (title, artist, aa, want) in cases {
        let info = convert(title, artist, aa);
        assert_eq!(info.title.as_deref(), Some(want), "{title} / {artist} / {aa}");
    }
    let mut info = MediaInfo { title: Some("Song Title".into()), artist: Some("Artist".into()), ..Default::default() };
    assert!(!media::convert_album_artist(&mut info).converted);
    assert_eq!((info.title.as_deref(), info.artist.as_deref()), (Some("Song Title"), Some("Artist")));
}

/// コンピレーションの曲は、アルバムアーティストが「Various Artists」などでも変換しない (曲ごとのアーティストを残す)
#[test]
fn compilation_tracks_are_left_unchanged() {
    let mut info = MediaInfo {
        title: Some("Song Title".into()),
        artist: Some("Guest A".into()),
        album_artist: Some("Various Artists".into()),
        compilation: true,
        ..Default::default()
    };
    let conversion = media::convert_album_artist(&mut info);
    assert!(!conversion.converted);
    assert!(!conversion.title_changed);
    assert_eq!(info.title.as_deref(), Some("Song Title"));
    assert_eq!(info.artist.as_deref(), Some("Guest A"));
    assert_eq!(info.album_artist.as_deref(), Some("Various Artists"));

    // ファイルのコンピレーションの印も見る。iPod に入れるコピーもそのまま
    let base = std::env::temp_dir().join(format!("zenpod-album-artist-comp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let src = base.join("song.mp3");
    std::fs::copy(fixture("plain.mp3"), &src).unwrap();
    media::write_tags(
        &src,
        &TagEdit {
            title: Some("Song Title".into()),
            artist: Some("Guest A".into()),
            album: Some("Album".into()),
            album_artist: Some("Various Artists".into()),
            ..Default::default()
        },
    )
    .unwrap();
    {
        use lofty::config::WriteOptions;
        use lofty::prelude::*;
        let mut tf = lofty::read_from_path(&src).unwrap();
        let tag = tf.primary_tag_mut().unwrap();
        tag.insert_text(ItemKey::FlagCompilation, "1".into());
        tag.save_to_path(&src, WriteOptions::default()).unwrap();
    }
    assert!(media::read_info(&src).unwrap().compilation);

    let root = base.join("ipod");
    fake_ipod(&root, false);
    let mut lib = Library::open(&root, Mode::Ipod, None).unwrap();
    let opts = AddOptions { auto_reading: false, artwork: false, album_artist_to_artist: true, ..Default::default() };
    let AddOutcome::Added { track, .. } = lib.add_file(&src, None, &opts).unwrap() else {
        panic!("added");
    };
    assert_eq!(
        (track.title.as_str(), track.artist.as_str(), track.album_artist.as_str()),
        ("Song Title", "Guest A", "Various Artists")
    );
    let dest = lib.track_file(track.id.parse().unwrap()).unwrap();
    let got = media::read_info(&dest).unwrap();
    assert_eq!(
        (got.title.as_deref(), got.artist.as_deref(), got.album_artist.as_deref()),
        (Some("Song Title"), Some("Guest A"), Some("Various Artists"))
    );
    assert!(got.compilation);
    // 変換しないので、元のタグのまま重複と分かる
    assert!(matches!(lib.add_file(&src, None, &opts).unwrap(), AddOutcome::Duplicate { .. }));
    let _ = std::fs::remove_dir_all(&base);
}

/// ポッドキャストは回の題名で照合するので変えない。オーディオブックもそのまま
#[test]
fn podcasts_and_audiobooks_are_left_unchanged() {
    let base = tempfile::tempdir().unwrap();
    for genre in ["Podcast", "Audiobook"] {
        let src = base.path().join(format!("{genre}.mp3"));
        std::fs::copy(fixture("plain.mp3"), &src).unwrap();
        let edit = TagEdit {
            title: Some("Episode 1".into()),
            artist: Some("Host".into()),
            album: Some("Show".into()),
            album_artist: Some("Network".into()),
            genre: Some(genre.into()),
            ..Default::default()
        };
        media::write_tags(&src, &edit).unwrap();
        let root = base.path().join(format!("ipod-{genre}"));
        fake_ipod(&root, false);
        let mut lib = Library::open(&root, Mode::Ipod, None).unwrap();
        let opts = AddOptions { auto_reading: false, artwork: false, album_artist_to_artist: true, ..Default::default() };
        let AddOutcome::Added { track, .. } = lib.add_file(&src, None, &opts).unwrap() else { panic!("{genre}") };
        assert_eq!((track.title.as_str(), track.artist.as_str(), track.album_artist.as_str()), ("Episode 1", "Host", "Network"), "{genre}");
    }
}
