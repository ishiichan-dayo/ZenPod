//! M4A / M4B の章 (オーディオブックなど) を読む。
//!
//! 章の持ち方は 2 つある。QuickTime の章 (音声のトラックの tref.chap が指す文字のトラック。iTunes が作る形) と、
//! Nero の章 (moov.udta.chpl)。iTunes と同じく QuickTime の章を先に見て、無ければ Nero の章を使う。
//! iPod はファイルの章を自分では読まず、iTunesDB に書いた一覧を使う。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use super::video::{be16, be32, be64, boxes, child, read_moov};

/// 章の数の上限 (壊れたファイルで延々と読まないため)
const MAX_CHAPTERS: usize = 5000;
/// 章の名前の長さの上限 (文字)
const MAX_TITLE: usize = 255;

/// 始まり (ミリ秒) と名前。始まりの順で、`duration_ms` より後ろの章は除く。
/// 2 つ以上無ければ空 (1 つだけなら分ける意味が無い)
pub fn read_chapters(path: &Path, duration_ms: u32) -> Vec<(u32, String)> {
    let Some((moov, _)) = read_moov(path) else { return Vec::new() };
    let mut list = quicktime(path, &moov).filter(|c| !c.is_empty()).or_else(|| nero(&moov)).unwrap_or_default();
    list.retain(|(start, _)| duration_ms == 0 || *start < duration_ms);
    list.sort_by_key(|(start, _)| *start);
    list.dedup_by_key(|(start, _)| *start);
    if list.len() < 2 {
        return Vec::new();
    }
    list.into_iter()
        .enumerate()
        .map(|(i, (start, title))| {
            let title: String = title.trim().chars().take(MAX_TITLE).collect();
            (start, if title.is_empty() { format!("Chapter {}", i + 1) } else { title })
        })
        .collect()
}

fn to_ms(time: u64, scale: u64) -> Option<u32> {
    u32::try_from(time as u128 * 1000 / scale.max(1) as u128).ok()
}

fn track_id(trak: &[u8]) -> Option<u32> {
    let tkhd = child(trak, b"tkhd")?;
    let at = if *tkhd.first()? == 1 { 20 } else { 12 };
    (tkhd.len() >= at + 4).then(|| be32(tkhd, at))
}

fn quicktime(path: &Path, moov: &[u8]) -> Option<Vec<(u32, String)>> {
    let traks: Vec<&[u8]> = boxes(moov).into_iter().filter(|(k, _)| k == b"trak").map(|(_, b)| b).collect();
    // 章のトラックは画像のこともある (章ごとの絵) ので、文字のものだけを使う
    let is_text = |t: &[u8]| {
        child(t, b"mdia").and_then(|m| child(m, b"hdlr")).and_then(|h| h.get(8..12)).is_some_and(|k| k == b"text" || k == b"sbtl")
    };
    let ids: Vec<u32> = traks
        .iter()
        .filter_map(|t| child(child(t, b"tref")?, b"chap"))
        .flat_map(|c| c.as_chunks::<4>().0.iter().map(|b| u32::from_be_bytes(*b)))
        .collect();
    let trak = traks.iter().find(|t| is_text(t) && track_id(t).is_some_and(|id| ids.contains(&id)))?;
    let mdia = child(trak, b"mdia")?;
    let mdhd = child(mdia, b"mdhd")?;
    let scale = be32(mdhd, if *mdhd.first()? == 1 { 20 } else { 12 }) as u64;
    if scale == 0 {
        return None;
    }
    let stbl = child(child(mdia, b"minf")?, b"stbl")?;
    let samples = sample_places(stbl)?;
    let stts = child(stbl, b"stts")?;
    let mut starts = Vec::with_capacity(samples.len());
    let mut time = 0u64;
    'outer: for e in stts.get(8..)?.as_chunks::<8>().0 {
        for _ in 0..be32(e, 0) {
            if starts.len() == samples.len() {
                break 'outer;
            }
            starts.push(time);
            time = time.checked_add(be32(e, 4) as u64)?;
        }
    }
    let mut f = File::open(path).ok()?;
    let mut out = Vec::with_capacity(starts.len());
    for (time, (at, size)) in starts.into_iter().zip(samples) {
        out.push((to_ms(time, scale)?, sample_text(&mut f, at, size)?));
    }
    Some(out)
}

/// 文字のトラックの 1 件ごとの (ファイルの中の位置, 大きさ)
fn sample_places(stbl: &[u8]) -> Option<Vec<(u64, u32)>> {
    let stsz = child(stbl, b"stsz")?;
    let (fixed, count) = (be32(stsz, 4), be32(stsz, 8) as usize);
    if count > MAX_CHAPTERS || (fixed == 0 && stsz.len() < 12 + count * 4) {
        return None;
    }
    let size_of = |i: usize| if fixed != 0 { fixed } else { be32(stsz, 12 + i * 4) };
    let chunks: Vec<u64> = match child(stbl, b"stco") {
        Some(c) => c.get(8..)?.as_chunks::<4>().0.iter().map(|b| be32(b, 0) as u64).collect(),
        None => child(stbl, b"co64")?.get(8..)?.as_chunks::<8>().0.iter().map(|b| be64(b, 0)).collect(),
    };
    // stsc: (この番号の塊から, 塊 1 つの件数, -)
    let runs: Vec<(u32, u32)> = child(stbl, b"stsc")?.get(8..)?.as_chunks::<12>().0.iter().map(|b| (be32(b, 0), be32(b, 4))).collect();
    let mut out = Vec::with_capacity(count);
    let mut run = 0;
    for (i, &chunk) in chunks.iter().enumerate() {
        while runs.get(run + 1).is_some_and(|r| r.0 as usize <= i + 1) {
            run += 1;
        }
        let mut at = chunk;
        for _ in 0..runs.get(run)?.1 {
            if out.len() == count {
                return Some(out);
            }
            let size = size_of(out.len());
            out.push((at, size));
            at = at.checked_add(size as u64)?;
        }
    }
    Some(out)
}

/// 文字の 1 件: 長さ (2 バイト) と、UTF-8 か BOM 付きの UTF-16
fn sample_text(f: &mut File, at: u64, size: u32) -> Option<String> {
    if size < 2 {
        return Some(String::new());
    }
    f.seek(SeekFrom::Start(at)).ok()?;
    let mut buf = vec![0u8; size.min(2 + u16::MAX as u32) as usize];
    f.read_exact(&mut buf).ok()?;
    let text = &buf[2..];
    let text = &text[..text.len().min(be16(&buf, 0) as usize)];
    let utf16 = |b: &[u8], conv: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b.as_chunks::<2>().0.iter().map(|c| conv(*c)).collect::<Vec<_>>());
    Some(match text {
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        _ => String::from_utf8_lossy(text).into_owned(),
    })
}

/// Nero の章: 版と印 (4)、版 1 なら予備 (4)、件数 (1)、件ごとに 始まり (100 ナノ秒、8)・長さ (1)・UTF-8
fn nero(moov: &[u8]) -> Option<Vec<(u32, String)>> {
    let chpl = child(child(moov, b"udta")?, b"chpl")?;
    let mut at = if *chpl.first()? == 0 { 4 } else { 8 };
    let count = *chpl.get(at)?;
    at += 1;
    let mut out = Vec::new();
    for _ in 0..count {
        let len = *chpl.get(at + 8)? as usize;
        let text = chpl.get(at + 9..at + 9 + len)?;
        out.push((to_ms(be64(chpl, at), 10_000_000)?, String::from_utf8_lossy(text).into_owned()));
        at += 9 + len;
    }
    Some(out)
}
