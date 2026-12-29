//! iPod nano 6G / 7G の SQLite のライブラリ。
//!
//! `sqlitedb` の本体が作る形は libgpod (2009 年、nano 5G のころ) のもので、6G / 7G の本体が使う表 (track_artist) や
//! 列 (album の sort_order など) が無い。ここでは、できた 5 つのデータベースを 6G / 7G の形に作り直し (`upgrade`)、
//! iPod に iTunes / Finder の書いたデータベースがあれば、その表の形・版・システムのプレイリスト・ZenPod が知らない値を
//! 残して曲とプレイリストだけを入れ替える (`retain`)。引き継げないときは作り直したものをそのまま使う。
//!
//! 由来: 表の定義と、引き継ぐ列の考え方は iOpenPod の `src/iPodDB/SQLiteDB/` (schema.py・retention.py・browse.py)
//! (Copyright (C) 2025-2026 John Gibbons。GPL-3.0-or-later) による。
//! container の行を作り直すと nano 7G が再起動を繰り返すという報告 (iOpenPod の Issue #356) があるので、iPod にある行は
//! 名前のほかは変えず、同じ報告に合わせて item の album_by_artist_order は NULL にする

use super::*;

/// 7G の Finder が書いた Library.itdb の user_version
const NANO7_USER_VERSION: i64 = 26;
/// version_info の device_update_level
const NANO6_UPDATE_LEVEL: i64 = 1104;
const NANO7_UPDATE_LEVEL: i64 = 1109;
const DATABASES: [&str; 5] = ["Library.itdb", "Locations.itdb", "Dynamic.itdb", "Extras.itdb", "Genius.itdb"];
/// 6G / 7G の形か (libgpod の形ではないか) を見分ける列
const REQUIRED: [(&str, &[&str]); 4] = [
    ("item", &["album_pid", "artist_pid", "track_artist_pid", "physical_order", "title_order", "album_order"]),
    ("track_artist", &["pid", "name"]),
    ("album", &["pid", "sort_order"]),
    ("container", &["pid", "distinguished_kind", "smart_criteria"]),
];

type Sql<T> = rusqlite::Result<T>;

/// `dir` にできている libgpod の形の 5 つを、6G / 7G の形にする。`itlp` は iPod の今の iTunes Library.itlp
pub(super) fn apply(dir: &Path, cx: &Cx, nano6: bool, itlp: &Path) -> Result<()> {
    upgrade_library(dir, cx, nano6).map_err(sql_err("Library.itdb"))?;
    set_kinds(dir, cx).map_err(sql_err("Locations.itdb"))?;
    upgrade_dynamic(dir).map_err(sql_err("Dynamic.itdb"))?;
    upgrade_extras(dir, cx).map_err(sql_err("Extras.itdb"))?;
    if !is_native(itlp) {
        log::info!("itlp: no iTunes database to keep, wrote a new one");
        return Ok(());
    }
    match retain(dir, cx, itlp) {
        Ok(()) => log::info!("itlp: kept the iTunes database"),
        Err(e) => log::warn!("itlp: could not keep the iTunes database: {e}"),
    }
    Ok(())
}

/// iPod の iTunes Library.itlp が 6G / 7G の形か。読めない・無い・以前の ZenPod が書いた libgpod の形なら false
pub(super) fn is_native(itlp: &Path) -> bool {
    let check = || -> Sql<bool> {
        let c = Connection::open_with_flags(itlp.join("Library.itdb"), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        for (table, need) in REQUIRED {
            let have = columns(&c, "main", table)?;
            if need.iter().any(|n| !have.iter().any(|(h, _)| h == n)) {
                return Ok(false);
            }
        }
        Ok(true)
    };
    check().unwrap_or(false)
}

/// 列の名前と、値を書かないときに入る値 (SQL の式)
fn columns(c: &Connection, schema: &str, table: &str) -> Sql<Vec<(String, String)>> {
    let mut st = c.prepare(&format!("PRAGMA {schema}.table_info({})", quote(table)))?;
    let rows = st.query_map([], |r| {
        let notnull: bool = r.get(3)?;
        let default: Option<String> = r.get(4)?;
        Ok((r.get(1)?, default.unwrap_or_else(|| if notnull { "0" } else { "NULL" }.into())))
    })?;
    rows.collect()
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn has_table(c: &Connection, table: &str) -> Sql<bool> {
    c.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_master WHERE type = 'table' AND name = ?)", [table], |r| r.get(0))
}

fn attach(c: &Connection, path: &Path, name: &str) -> Sql<()> {
    c.execute(&format!("ATTACH DATABASE ? AS {name}"), [path.to_string_lossy()]).map(|_| ())
}

// ---------------- 6G / 7G の形に作り直す ----------------

/// `schema` の新しいデータベースを作り、`tables` の同じ名前の列を写してから `fill` で足りない値を入れて置き換える
fn rebuild(dir: &Path, file: &str, schema: &str, tables: &[&str], fill: impl FnOnce(&Connection) -> Sql<()>) -> Sql<()> {
    let new = dir.join(format!("new-{file}"));
    {
        let c = Connection::open(&new)?;
        c.execute_batch("PRAGMA synchronous = OFF;")?;
        c.execute_batch(schema)?;
        attach(&c, &dir.join(file), "p")?;
        c.execute_batch("BEGIN;")?;
        for t in tables {
            let old = columns(&c, "p", t)?;
            let cols: Vec<String> =
                columns(&c, "main", t)?.into_iter().filter(|(n, _)| old.iter().any(|(o, _)| o == n)).map(|(n, _)| quote(&n)).collect();
            let cols = cols.join(",");
            c.execute_batch(&format!("INSERT INTO main.{t} ({cols}) SELECT {cols} FROM p.{t};"))?;
        }
        fill(&c)?;
        c.execute_batch("COMMIT;")?;
    }
    fs::rename(&new, dir.join(file)).map_err(io_err)
}

fn io_err(e: std::io::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(e))
}

/// 6G / 7G の artist の表はアルバムアーティスト (無ければアーティスト)、track_artist が曲のアーティスト
fn browse_artist(t: &Track) -> Option<&str> {
    t.album_artist().or(t.artist())
}

fn upgrade_library(dir: &Path, cx: &Cx, nano6: bool) -> Sql<()> {
    const TABLES: [&str; 9] =
        ["db_info", "genre_map", "item", "avformat_info", "video_info", "container", "item_to_container", "album", "composer"];
    let db = cx.db;
    let library = rd64(&db.header, 0x48);
    rebuild(dir, "Library.itdb", LIBRARY_SCHEMA, &TABLES, |c| {
        let level = if nano6 { NANO6_UPDATE_LEVEL } else { NANO7_UPDATE_LEVEL };
        c.execute("INSERT INTO version_info SELECT id, 1, minor, 0, 0, ?, platform FROM p.version_info", [level])?;
        if !nano6 {
            c.pragma_update(None, "user_version", NANO7_USER_VERSION)?;
        }
        c.execute_batch(
            "INSERT INTO track_artist (pid, name, name_order, sort_name) SELECT pid, name, name_order, sort_name FROM p.artist;
             UPDATE item SET track_artist_pid = artist_pid;",
        )?;
        let by_artist = Orders::new(&db.tracks, OrderField::AlbumByArtist);
        let mut artist = c.prepare("INSERT OR IGNORE INTO artist (pid, kind, artwork_status, artwork_album_pid, name, name_order, sort_name) VALUES (?,2,0,0,?,?,?)")?;
        let mut no_album = c.prepare("INSERT OR IGNORE INTO album (pid, kind, name_order, all_compilations, season_number, is_unknown) VALUES (?,2,?,0,0,1)")?;
        let mut item = c.prepare(
            "UPDATE item SET artist_pid = ?2, album_pid = coalesce(?3, album_pid), physical_order = ?4, has_lyrics = ?5, date_released = ?6,
             album_by_artist_order = NULL, artwork_status = (artwork_status = 1) WHERE pid = ?1",
        )?;
        let ranks = album_ranks(&db.tracks);
        for (i, t) in db.tracks.iter().enumerate() {
            let name = browse_artist(t);
            let artist_pid = name.map_or(0, |n| derived_pid(library, "artist", n));
            if let Some(n) = name {
                let order = by_artist.of(t, OrderField::AlbumByArtist);
                artist.execute(rusqlite::params![artist_pid as i64, n, order, sort_field(t, OrderField::AlbumByArtist)])?;
            }
            // アルバム名の無い曲は、アーティストごとの「不明なアルバム」に入れる
            let unknown = t.album().is_none().then(|| derived_pid(library, "no album", name.unwrap_or("")) as i64);
            if let Some(pid) = unknown {
                no_album.execute([pid, ranks.get(&album_rank_key(t)).copied().unwrap_or(0)])?;
            }
            let released = if t.time_released_mac() == 0 { int(0) } else { cx.time(t.time_released_mac()) };
            item.execute(rusqlite::params![t.dbid() as i64, artist_pid as i64, unknown, i as i64, t.lyrics_flag(), released])?;
        }
        let mut kind = c.prepare("INSERT INTO location_kind_map (id, kind) VALUES (?,?)")?;
        for (name, id) in kinds(db) {
            kind.execute(rusqlite::params![id, name])?;
        }
        let mut size = c.prepare("INSERT INTO track_size_calc (pid, kind, size) VALUES (?,?,?)")?;
        let video = MEDIA_MOVIE | MEDIA_TVSHOW;
        let sum = |f: &dyn Fn(u32) -> bool| db.tracks.iter().filter(|t| f(t.mediatype())).map(|t| t.size() as i64).sum::<i64>();
        size.execute(rusqlite::params![1, "audio", sum(&|k| k & (video | MEDIA_MUSICVIDEO) == 0)])?;
        size.execute(rusqlite::params![2, "video", sum(&|k| k & video != 0)])?;
        size.execute(rusqlite::params![3, "music_video", sum(&|k| k & MEDIA_MUSICVIDEO != 0)])?;
        c.execute_batch(BROWSE_SQL)
    })
}

/// アルバム・アーティストなどの、曲から数える値
const BROWSE_SQL: &str = "
UPDATE genre_map SET genre_order = g.o, has_music = g.m, artist_count_calc = g.ar, album_count_calc = g.al, compilation_count_calc = g.co
 FROM (SELECT genre_id AS id, max(genre_order) AS o, max(is_song OR is_music_video) AS m, count(DISTINCT artist_pid) AS ar,
       count(DISTINCT album_pid) AS al, count(DISTINCT CASE WHEN is_compilation THEN album_pid END) AS co FROM item GROUP BY genre_id) AS g
 WHERE g.id = genre_map.id;
UPDATE album SET kind = CASE WHEN g.pod THEN 3 ELSE 2 END, artist_pid = g.artist, has_songs = g.s, has_music_videos = g.v, has_movies = g.mo,
  sort_order = g.o, sort_name = g.sort, all_compilations = g.allc, has_any_compilations = g.anyc, artist_count_calc = g.ar, item_count = g.n,
  user_rating = 0, season_number = coalesce(season_number, 0), artwork_status = artwork_item_pid IS NOT NULL, artwork_item_pid = coalesce(artwork_item_pid, 0)
 FROM (SELECT album_pid AS pid, min(is_podcast) AS pod, min(artist_pid) AS artist, max(is_song) AS s, max(is_music_video) AS v, max(is_movie) AS mo,
       min(album_order) AS o, min(sort_album) AS sort, min(is_compilation) AS allc, max(is_compilation) AS anyc,
       count(DISTINCT track_artist_pid) AS ar, count(*) AS n FROM item GROUP BY album_pid) AS g
 WHERE g.pid = album.pid;
UPDATE album SET artist_order = coalesce((SELECT name_order FROM artist WHERE artist.pid = album.artist_pid), 100);
UPDATE artist SET has_songs = g.s, has_music_videos = g.v
 FROM (SELECT artist_pid AS pid, max(is_song) AS s, max(is_music_video) AS v FROM item GROUP BY artist_pid) AS g WHERE g.pid = artist.pid;
UPDATE artist SET artwork_status = 1, artwork_album_pid = g.album
 FROM (SELECT artist_pid AS pid, min(pid) AS album FROM album WHERE artwork_status = 1 GROUP BY artist_pid) AS g WHERE g.pid = artist.pid;
UPDATE track_artist SET has_songs = g.s, has_music_videos = g.v, has_non_compilation_tracks = g.nc, album_count = g.al
 FROM (SELECT track_artist_pid AS pid, max(is_song) AS s, max(is_music_video) AS v, max(NOT is_compilation) AS nc,
       count(DISTINCT album_pid) AS al FROM item GROUP BY track_artist_pid) AS g WHERE g.pid = track_artist.pid;
UPDATE composer SET has_music = g.m
 FROM (SELECT composer_pid AS pid, max(is_song OR is_music_video) AS m FROM item GROUP BY composer_pid) AS g WHERE g.pid = composer.pid;
";

/// 種類の名前 ("MPEG audio file" など) の番号。出てきた順に 1 から
fn kinds(db: &ITunesDb) -> Vec<(&str, i64)> {
    let mut out: Vec<(&str, i64)> = Vec::new();
    for k in db.tracks.iter().filter_map(|t| t.string(MHOD_FILETYPE)) {
        if !out.iter().any(|(n, _)| *n == k) {
            out.push((k, out.len() as i64 + 1));
        }
    }
    out
}

/// location の kind_id を location_kind_map の番号にする (libgpod は mediatype を入れている)
fn set_kinds(dir: &Path, cx: &Cx) -> Sql<()> {
    let kinds: HashMap<&str, i64> = kinds(cx.db).into_iter().collect();
    let c = Connection::open(dir.join("Locations.itdb"))?;
    c.execute_batch("PRAGMA synchronous = OFF; BEGIN;")?;
    {
        let mut st = c.prepare("UPDATE location SET kind_id = ? WHERE item_pid = ?")?;
        for t in &cx.db.tracks {
            st.execute([t.string(MHOD_FILETYPE).map_or(0, |k| kinds[k]), t.dbid() as i64])?;
        }
    }
    c.execute_batch("COMMIT;")
}

fn upgrade_dynamic(dir: &Path) -> Sql<()> {
    rebuild(dir, "Dynamic.itdb", DYNAMIC_SCHEMA, &["item_stats", "container_ui"], |c| {
        c.execute_batch("UPDATE item_stats SET play_count_user_original = play_count_user, skip_count_user_original = skip_count_user;")
    })
}

fn upgrade_extras(dir: &Path, cx: &Cx) -> Sql<()> {
    rebuild(dir, "Extras.itdb", EXTRAS_SCHEMA, &[], |c| {
        let mut st = c.prepare("INSERT INTO chapter (item_pid, data) VALUES (?,?)")?;
        for t in cx.db.tracks.iter().filter(|t| t.chapter_mhod().is_some()) {
            st.execute(rusqlite::params![t.dbid() as i64, chapter_blob(t.chapter_mhod())])?;
        }
        Ok(())
    })
}

// ---------------- iTunes / Finder の書いたデータベースを残す ----------------

/// iPod のデータベースの写し (`old-…`) に曲とプレイリストを入れ、全部できたら `dir` のものと置き換える
fn retain(dir: &Path, cx: &Cx, itlp: &Path) -> Sql<()> {
    for f in DATABASES {
        fs::copy(itlp.join(f), dir.join(format!("old-{f}"))).map_err(io_err)?;
    }
    let open = |f: &str| -> Sql<Connection> {
        let c = Connection::open(dir.join(format!("old-{f}")))?;
        c.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)?;
        c.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA synchronous = OFF;")?;
        let ok: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if ok != "ok" {
            return Err(rusqlite::Error::InvalidColumnName(format!("{f}: {ok}")));
        }
        attach(&c, &dir.join(f), "f")?;
        c.execute_batch("BEGIN;")?;
        Ok(c)
    };
    let library = open("Library.itdb")?;
    let kinds = retain_library(&library, cx)?;
    library.execute_batch("COMMIT;")?;
    // Windows では開いたままのファイルの名前を変えられないので、1 つずつ閉じる
    drop(library);

    let c = open("Locations.itdb")?;
    let base = base_location(&c)?;
    c.execute("UPDATE f.location SET base_location_id = ?", [base])?;
    c.execute_batch(&format!("UPDATE f.location SET kind_id = CASE kind_id {kinds} ELSE 0 END;"))?;
    merge(&c, "location", &["item_pid", "sub_id"], &["file_creator", "file_type", "num_dir_levels_file", "num_dir_levels_lib"])?;
    c.execute_batch("COMMIT;")?;
    drop(c);

    let c = open("Dynamic.itdb")?;
    attach_library(&c, dir)?;
    merge(&c, "item_stats", &["item_pid"], &["rental_expired", "genius_id"])?;
    // プレイリストの並べ方は本体で変えられるので、iPod にある行を残す
    c.execute_batch("INSERT OR IGNORE INTO main.container_ui (container_pid, play_order, album_field_order) SELECT container_pid, play_order, album_field_order FROM f.container_ui;")?;
    prune(&c, &["container_ui", "rental_info"])?;
    c.execute_batch("COMMIT;")?;
    drop(c);

    let c = open("Extras.itdb")?;
    attach_library(&c, dir)?;
    c.execute_batch("INSERT OR REPLACE INTO main.chapter (item_pid, data) SELECT item_pid, data FROM f.chapter;")?;
    prune(&c, &["chapter", "lyrics"])?;
    c.execute_batch("COMMIT;")?;
    drop(c);

    open("Genius.itdb")?.execute_batch("COMMIT;")?;
    for f in DATABASES {
        fs::rename(dir.join(format!("old-{f}")), dir.join(f)).map_err(io_err)?;
    }
    Ok(())
}

/// できたばかりの Library.itdb を l としてつなぐ (無くなった曲・プレイリストの行を消すため)
fn attach_library(c: &Connection, dir: &Path) -> Sql<()> {
    c.execute_batch("COMMIT;")?;
    attach(c, &dir.join("old-Library.itdb"), "l")?;
    c.execute_batch("BEGIN;")
}

/// 曲・プレイリストが無くなった行を消す。表が無ければ何もしない
fn prune(c: &Connection, tables: &[&str]) -> Sql<()> {
    for t in tables.iter().filter(|t| has_table(c, t).unwrap_or(false)) {
        for (column, table) in [("item_pid", "item"), ("container_pid", "container")] {
            if columns(c, "main", t)?.iter().any(|(n, _)| n == column) {
                c.execute_batch(&format!("DELETE FROM main.{t} WHERE {column} NOT IN (SELECT pid FROM {table});"))?;
            }
        }
    }
    Ok(())
}

/// `main` の表の行を `f` の行に入れ替える。同じ鍵の行が前からあれば、`keep` の列と `f` に無い列は前の値を残す
fn merge(c: &Connection, table: &str, keys: &[&str], keep: &[&str]) -> Sql<()> {
    let fresh = columns(c, "f", table)?;
    let (mut names, mut values) = (Vec::new(), Vec::new());
    for (name, default) in columns(c, "main", table)? {
        let q = quote(&name);
        let has = fresh.iter().any(|(n, _)| *n == name);
        values.push(if has && !keep.contains(&name.as_str()) {
            format!("f.{q}")
        } else {
            let new = if has { format!("f.{q}") } else { default };
            format!("CASE WHEN o.{} IS NULL THEN {new} ELSE o.{q} END", keys[0])
        });
        names.push(q);
    }
    let on: Vec<String> = keys.iter().map(|k| format!("o.{k} = f.{k}")).collect();
    c.execute_batch(&format!(
        "CREATE TEMP TABLE o AS SELECT * FROM main.{table};
         CREATE INDEX temp.o_key ON o ({});
         DELETE FROM main.{table};
         INSERT INTO main.{table} ({}) SELECT {} FROM f.{table} AS f LEFT JOIN temp.o AS o ON {} ORDER BY f.rowid;
         DROP TABLE temp.o;",
        keys.join(","),
        names.join(","),
        values.join(","),
        on.join(" AND ")
    ))
}

/// iPod_Control/Music の番号 (無ければ足す)
fn base_location(c: &Connection) -> Sql<i64> {
    const FIND: &str = "SELECT id FROM main.base_location WHERE path = 'iPod_Control/Music'";
    c.execute_batch(&format!(
        "INSERT INTO main.base_location (id, path) SELECT (SELECT coalesce(max(id), 0) + 1 FROM main.base_location), 'iPod_Control/Music' WHERE NOT EXISTS ({FIND});"
    ))?;
    c.query_row(FIND, [], |r| r.get(0))
}

/// Library.itdb。戻り値は location の kind_id を付け替える SQL の「WHEN 新 THEN iPod の番号」の並び
fn retain_library(c: &Connection, cx: &Cx) -> Sql<String> {
    retain_containers(c, cx)?;
    // ZenPod が iTunesDB から写していない列
    let item = [
        "revision_level", "content_rating", "content_rating_level", "is_user_disabled", "part_of_gapless_album", "chosen_by_auto_fill",
        "total_burn_time_ms", "eq_preset", "radio_stream_status", "genius_id", "category_id", "description_long", "collection_description",
        "copyright", "is_home_video", "is_tone", "is_voice_memo", "is_book", "is_itunes_u", "is_digital_booklet",
    ];
    merge(c, "item", &["pid"], &item)?;
    merge(c, "avformat_info", &["item_pid", "sub_id"], &["channels", "duration", "analysis_inhibit_flags", "audio_fingerprint"])?;
    let video = [
        "has_alternate_audio", "has_subtitles", "characteristics_valid", "has_closed_captions", "is_self_contained", "is_compressed",
        "is_anamorphic", "is_hd", "audio_language", "audio_track_index", "audio_track_id", "subtitle_language", "subtitle_track_index",
        "subtitle_track_id", "extended_content_rating", "movie_info",
    ];
    merge(c, "video_info", &["item_pid"], &video)?;
    merge(c, "album", &["pid"], &["user_rating", "feed_url"])?;
    merge(c, "artist", &["pid"], &[])?;
    merge(c, "track_artist", &["pid"], &[])?;
    merge(c, "composer", &["pid"], &[])?;
    merge(c, "genre_map", &["id"], &[])?;
    if has_table(c, "track_size_calc")? {
        c.execute_batch("UPDATE main.track_size_calc SET size = n.size FROM f.track_size_calc AS n WHERE n.kind = main.track_size_calc.kind;")?;
    }
    prune(c, &["store_info", "podcast_info", "video_characteristics", "container_seed"])?;

    let mut whens = String::new();
    for (kind, id) in kinds(cx.db) {
        c.execute(
            "INSERT OR IGNORE INTO main.location_kind_map (id, kind) VALUES ((SELECT coalesce(max(id), 0) + 1 FROM main.location_kind_map), ?)",
            [kind],
        )?;
        let old: i64 = c.query_row("SELECT id FROM main.location_kind_map WHERE kind = ?", [kind], |r| r.get(0))?;
        whens.push_str(&format!(" WHEN {id} THEN {old}"));
    }
    if whens.is_empty() {
        whens.push_str("WHEN 0 THEN 0");
    }
    Ok(whens)
}

/// プレイリスト。iPod にある行は名前のほかは変えない。システムのプレイリスト (distinguished_kind が 1〜10) は
/// ZenPod の一覧に無いので、消さずに残す
fn retain_containers(c: &Connection, cx: &Cx) -> Sql<()> {
    // 中身を持っていたシステムのプレイリストは、今の曲の種類から入れ直す
    let system: Vec<(i64, i64)> = c
        .prepare(
            "SELECT pid, distinguished_kind FROM main.container WHERE distinguished_kind BETWEEN 1 AND 10
             AND pid NOT IN (SELECT pid FROM f.container) AND pid IN (SELECT container_pid FROM main.item_to_container)",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Sql<_>>()?;
    c.execute_batch(
        "DELETE FROM main.container WHERE pid NOT IN (SELECT pid FROM f.container) AND NOT coalesce(distinguished_kind BETWEEN 1 AND 10, 0);
         UPDATE main.container SET name = n.name FROM f.container AS n WHERE n.pid = main.container.pid AND n.name IS NOT main.container.name;
         DELETE FROM main.item_to_container;
         INSERT INTO main.item_to_container (item_pid, container_pid, physical_order) SELECT item_pid, container_pid, physical_order FROM f.item_to_container;",
    )?;
    for (pid, kind) in system {
        let mask = match kind {
            1 => MEDIA_MOVIE | MEDIA_MUSICVIDEO | MEDIA_TVSHOW,
            2 => MEDIA_MOVIE,
            3 => MEDIA_TVSHOW,
            4 => 1,
            5 => 1 << 3,
            _ => 0,
        };
        c.execute(
            "INSERT INTO main.item_to_container (item_pid, container_pid, physical_order)
             SELECT pid, ?1, row_number() OVER (ORDER BY physical_order) - 1 FROM f.item WHERE media_kind & ?2",
            [pid, mask as i64],
        )?;
    }
    for pl in &cx.db.playlists {
        let id = pl.id() as i64;
        let old: Option<Option<Vec<u8>>> = match c.query_row("SELECT smart_criteria FROM main.container WHERE pid = ?", [id], |r| r.get(0)) {
            Ok(v) => Some(v),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(e) => return Err(e),
        };
        match old {
            None => {
                let shared: Vec<String> = {
                    let fresh = columns(c, "f", "container")?;
                    columns(c, "main", "container")?.into_iter().map(|(n, _)| n).filter(|n| n != "name_order" && fresh.iter().any(|(f, _)| f == n)).collect()
                };
                let cols = shared.iter().map(|n| quote(n)).collect::<Vec<_>>().join(",");
                c.execute(
                    &format!("INSERT INTO main.container ({cols}, name_order) SELECT {cols}, (SELECT coalesce(max(name_order), 0) + 100 FROM main.container) FROM f.container WHERE pid = ?"),
                    [id],
                )?;
            }
            Some(criteria) => {
                // ZenPod で条件を変えたら、前の条件は残さない (中身は item_to_container にある)
                if criteria.is_some_and(|b| pl.rules_blob() != Some(b.as_slice())) {
                    c.execute("UPDATE main.container SET smart_criteria = NULL WHERE pid = ?", [id])?;
                }
                if !pl.is_smart() {
                    c.execute("UPDATE main.container SET media_kinds = (SELECT media_kinds FROM f.container WHERE pid = ?1) WHERE pid = ?1", [id])?;
                }
            }
        }
    }
    c.execute_batch("UPDATE main.container SET parent_pid = 0 WHERE parent_pid NOT IN (SELECT pid FROM main.container);")?;
    // master の行も上で入れてある。版と本体の設定は残し、ライブラリとマスターの番号だけ合わせる
    if c.query_row("SELECT count(*) FROM main.db_info", [], |r| r.get::<_, i64>(0))? == 0 {
        c.execute_batch("INSERT INTO main.db_info SELECT * FROM f.db_info;")
    } else {
        c.execute_batch("UPDATE main.db_info SET pid = n.pid, primary_container_pid = n.primary_container_pid FROM f.db_info AS n;")
    }
}

// ============================================================
// 表の定義
// ============================================================

const LIBRARY_SCHEMA: &str = "CREATE TABLE version_info (id INTEGER PRIMARY KEY, major INTEGER, minor INTEGER, compatibility INTEGER DEFAULT 0, update_level INTEGER DEFAULT 0, device_update_level INTEGER DEFAULT 0, platform INTEGER DEFAULT 0);\n\
      CREATE TABLE db_info (pid INTEGER NOT NULL PRIMARY KEY, primary_container_pid INTEGER, media_folder_url TEXT, audio_language INTEGER, subtitle_language INTEGER, genius_cuid TEXT, bib BLOB, rib BLOB);\n\
      CREATE TABLE genre_map (id INTEGER NOT NULL PRIMARY KEY, genre TEXT NOT NULL UNIQUE, genre_order INTEGER DEFAULT 0, is_unknown INTEGER DEFAULT 0, has_music INTEGER DEFAULT 0, artist_count_calc INTEGER NOT NULL DEFAULT 0, album_count_calc INTEGER NOT NULL DEFAULT 0, compilation_count_calc INTEGER NOT NULL DEFAULT 0);\n\
      CREATE TABLE location_kind_map (id INTEGER NOT NULL PRIMARY KEY, kind TEXT NOT NULL UNIQUE);\n\
      CREATE TABLE category_map (id INTEGER NOT NULL PRIMARY KEY, category TEXT NOT NULL UNIQUE);\n\
      CREATE TABLE item (pid INTEGER NOT NULL PRIMARY KEY, revision_level INTEGER, media_kind INTEGER DEFAULT 0, is_song INTEGER DEFAULT 0, is_audio_book INTEGER DEFAULT 0, is_music_video INTEGER DEFAULT 0, is_movie INTEGER DEFAULT 0, is_tv_show INTEGER DEFAULT 0, is_home_video INTEGER DEFAULT 0, is_ringtone INTEGER DEFAULT 0, is_tone INTEGER DEFAULT 0, is_voice_memo INTEGER DEFAULT 0, is_book INTEGER DEFAULT 0, is_rental INTEGER DEFAULT 0, is_itunes_u INTEGER DEFAULT 0, is_digital_booklet INTEGER DEFAULT 0, is_podcast INTEGER DEFAULT 0, date_modified INTEGER DEFAULT 0, year INTEGER DEFAULT 0, content_rating INTEGER DEFAULT 0, content_rating_level INTEGER DEFAULT 0, is_compilation INTEGER, is_user_disabled INTEGER DEFAULT 0, remember_bookmark INTEGER DEFAULT 0, exclude_from_shuffle INTEGER DEFAULT 0, part_of_gapless_album INTEGER DEFAULT 0, chosen_by_auto_fill INTEGER DEFAULT 0, artwork_status INTEGER, artwork_cache_id INTEGER DEFAULT 0, start_time_ms REAL DEFAULT 0, stop_time_ms REAL DEFAULT 0, total_time_ms REAL DEFAULT 0, total_burn_time_ms REAL, track_number INTEGER DEFAULT 0, track_count INTEGER DEFAULT 0, disc_number INTEGER DEFAULT 0, disc_count INTEGER DEFAULT 0, bpm INTEGER DEFAULT 0, relative_volume INTEGER, eq_preset TEXT, radio_stream_status TEXT, genius_id INTEGER DEFAULT 0, genre_id INTEGER DEFAULT 0, category_id INTEGER DEFAULT 0, album_pid INTEGER DEFAULT 0, artist_pid INTEGER DEFAULT 0, composer_pid INTEGER DEFAULT 0, title TEXT, artist TEXT, album TEXT, album_artist TEXT, composer TEXT, sort_title TEXT, sort_artist TEXT, sort_album TEXT, sort_album_artist TEXT, sort_composer TEXT, title_order INTEGER, artist_order INTEGER, album_order INTEGER, genre_order INTEGER, composer_order INTEGER, album_artist_order INTEGER, album_by_artist_order INTEGER, series_name_order INTEGER, comment TEXT, grouping TEXT, description TEXT, description_long TEXT, collection_description TEXT, copyright TEXT, track_artist_pid INTEGER DEFAULT 0, physical_order INTEGER, has_lyrics INTEGER DEFAULT 0, date_released INTEGER DEFAULT 0);\n\
      CREATE TABLE album (pid INTEGER NOT NULL PRIMARY KEY, kind INTEGER, artwork_status INTEGER, artwork_item_pid INTEGER, artist_pid INTEGER, user_rating INTEGER, name TEXT, name_order INTEGER, all_compilations INTEGER, feed_url TEXT, season_number INTEGER, is_unknown INTEGER DEFAULT 0, has_songs INTEGER DEFAULT 0, has_music_videos INTEGER DEFAULT 0, sort_order INTEGER DEFAULT 0, artist_order INTEGER DEFAULT 0, has_any_compilations INTEGER DEFAULT 0, sort_name TEXT, artist_count_calc INTEGER NOT NULL DEFAULT 0, has_movies INTEGER DEFAULT 0, item_count INTEGER DEFAULT 0);\n\
      CREATE TABLE artist (pid INTEGER NOT NULL PRIMARY KEY, kind INTEGER, artwork_status INTEGER, artwork_album_pid INTEGER, name TEXT, name_order INTEGER, sort_name TEXT, is_unknown INTEGER DEFAULT 0, has_songs INTEGER DEFAULT 0, has_music_videos INTEGER DEFAULT 0);\n\
      CREATE TABLE track_artist (pid INTEGER NOT NULL PRIMARY KEY, name TEXT, name_order INTEGER, sort_name TEXT, has_songs INTEGER DEFAULT 0, has_music_videos INTEGER DEFAULT 0, has_non_compilation_tracks INTEGER DEFAULT 0, is_unknown INTEGER DEFAULT 0, album_count INTEGER DEFAULT 0);\n\
      CREATE TABLE composer (pid INTEGER NOT NULL PRIMARY KEY, name TEXT, name_order INTEGER, sort_name TEXT, is_unknown INTEGER DEFAULT 0, has_music INTEGER DEFAULT 0);\n\
      CREATE TABLE avformat_info (item_pid INTEGER NOT NULL, sub_id INTEGER NOT NULL DEFAULT 0, audio_format INTEGER, bit_rate INTEGER DEFAULT 0, channels INTEGER DEFAULT 0, sample_rate REAL DEFAULT 0, duration INTEGER, gapless_heuristic_info INTEGER, gapless_encoding_delay INTEGER, gapless_encoding_drain INTEGER, gapless_last_frame_resynch INTEGER, analysis_inhibit_flags INTEGER, audio_fingerprint INTEGER, volume_normalization_energy INTEGER, PRIMARY KEY (item_pid, sub_id));\n\
      CREATE TABLE container (pid INTEGER NOT NULL PRIMARY KEY, distinguished_kind INTEGER, date_created INTEGER, date_modified INTEGER, name TEXT, name_order INTEGER, parent_pid INTEGER, media_kinds INTEGER, workout_template_id INTEGER, is_hidden INTEGER, smart_is_folder INTEGER, smart_is_dynamic INTEGER, smart_is_filtered INTEGER, smart_is_genius INTEGER, smart_enabled_only INTEGER, smart_is_limited INTEGER, smart_limit_kind INTEGER, smart_limit_order INTEGER, smart_evaluation_order INTEGER, smart_limit_value INTEGER, smart_reverse_limit_order INTEGER, smart_criteria BLOB, description TEXT);\n\
      CREATE TABLE item_to_container (item_pid INTEGER, container_pid INTEGER, physical_order INTEGER, shuffle_order INTEGER);\n\
      CREATE TABLE container_seed (container_pid INTEGER NOT NULL, item_pid INTEGER NOT NULL, seed_order INTEGER DEFAULT 0, UNIQUE (container_pid, item_pid));\n\
      CREATE TABLE video_info (item_pid INTEGER NOT NULL PRIMARY KEY, has_alternate_audio INTEGER, has_subtitles INTEGER, characteristics_valid INTEGER, has_closed_captions INTEGER, is_self_contained INTEGER, is_compressed INTEGER, is_anamorphic INTEGER, is_hd INTEGER, season_number INTEGER, audio_language INTEGER, audio_track_index INTEGER, audio_track_id INTEGER, subtitle_language INTEGER, subtitle_track_index INTEGER, subtitle_track_id INTEGER, series_name TEXT, sort_series_name TEXT, episode_id TEXT, episode_sort_id INTEGER, network_name TEXT, extended_content_rating TEXT, movie_info TEXT);\n\
      CREATE TABLE video_characteristics (item_pid INTEGER, sub_id INTEGER DEFAULT 0, track_id INTEGER, height INTEGER, width INTEGER, depth INTEGER, codec INTEGER, frame_rate REAL, percentage_encrypted REAL, bit_rate INTEGER, peak_bit_rate INTEGER, buffer_size INTEGER, profile INTEGER, level INTEGER, complexity_level INTEGER, UNIQUE (item_pid, sub_id, track_id));\n\
      CREATE TABLE podcast_info (item_pid INTEGER NOT NULL PRIMARY KEY, date_released INTEGER DEFAULT 0, external_guid TEXT, feed_url TEXT, feed_keywords TEXT);\n\
      CREATE TABLE store_info (item_pid INTEGER NOT NULL PRIMARY KEY, store_kind INTEGER, date_purchased INTEGER DEFAULT 0, date_released INTEGER DEFAULT 0, account_id INTEGER, key_versions INTEGER, key_platform_id INTEGER, key_id INTEGER, key_id2 INTEGER, store_item_id INTEGER, artist_id INTEGER, composer_id INTEGER, genre_id INTEGER, playlist_id INTEGER, storefront_id INTEGER, store_link_id INTEGER, relevance REAL, popularity REAL, xid TEXT, flavor TEXT);\n\
      CREATE TABLE store_link (id INTEGER NOT NULL PRIMARY KEY, url TEXT);\n\
      CREATE TABLE track_size_calc (pid INTEGER NOT NULL PRIMARY KEY, kind TEXT NOT NULL UNIQUE, size INTEGER NOT NULL);\n\
      CREATE INDEX idx_item_album_pid ON item (album_pid);\n\
      CREATE INDEX idx_item_track_artist_pid ON item (track_artist_pid);\n\
      CREATE INDEX item_album_order_idx ON item (album_order, disc_number, track_number, artist_order, sort_title, physical_order);\n\
      CREATE INDEX item_artist_sort_order_idx ON item (artist_order, album_order, disc_number, track_number, sort_title, physical_order);\n\
      CREATE INDEX item_composer_order_idx ON item (composer_pid, composer_order, media_kind);\n\
      CREATE INDEX item_genre_id_idx ON item (genre_id);\n\
      CREATE INDEX item_title_order_idx ON item (title_order, media_kind);\n\
      CREATE INDEX item_to_container_container_pid_idx ON item_to_container (container_pid, physical_order, item_pid);\n\
      CREATE INDEX item_to_container_physical_order_idx ON item_to_container (physical_order);";

const DYNAMIC_SCHEMA: &str = "CREATE TABLE item_stats (item_pid INTEGER NOT NULL PRIMARY KEY, has_been_played INTEGER DEFAULT 0, date_played INTEGER DEFAULT 0, play_count_user INTEGER DEFAULT 0, play_count_recent INTEGER DEFAULT 0, date_skipped INTEGER DEFAULT 0, skip_count_user INTEGER DEFAULT 0, skip_count_recent INTEGER DEFAULT 0, bookmark_time_ms REAL, bookmark_time_ms_common REAL, user_rating INTEGER DEFAULT 0, user_rating_common INTEGER DEFAULT 0, rental_expired INTEGER DEFAULT 0, play_count_user_original INTEGER DEFAULT 0, skip_count_user_original INTEGER DEFAULT 0, genius_id INTEGER DEFAULT 0);\n\
      CREATE TABLE container_ui (container_pid INTEGER NOT NULL PRIMARY KEY, play_order INTEGER DEFAULT 0, is_reversed INTEGER DEFAULT 0, album_field_order INTEGER DEFAULT 0, repeat_mode INTEGER DEFAULT 0, shuffle_items INTEGER DEFAULT 0, has_been_shuffled INTEGER DEFAULT 0);\n\
      CREATE TABLE rental_info (item_pid INTEGER NOT NULL PRIMARY KEY, rental_date_started INTEGER DEFAULT 0, rental_duration INTEGER DEFAULT 0, rental_playback_date_started INTEGER DEFAULT 0, rental_playback_duration INTEGER DEFAULT 0, is_demo INTEGER DEFAULT 0);";

const EXTRAS_SCHEMA: &str = "CREATE TABLE chapter (item_pid INTEGER NOT NULL PRIMARY KEY, data BLOB);\n\
      CREATE TABLE lyrics (item_pid INTEGER NOT NULL PRIMARY KEY, checksum INTEGER, lyrics TEXT);";
