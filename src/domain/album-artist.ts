// 転送時の「アルバムアーティストをアーティストに変換する」と同じ規則。
// PC の曲が iPod の上で変換後のタグになっているかを「On iPod」の判定でも見られるよう、
// Rust の media::convert_album_artist と同じヒューリスティックを画面側にも持つ

const FEAT_MARKERS = ["featuring", "feat.", "feat", "ft.", "ft", "avec"];
const SEPARATORS = new Set([",", ";", "&", "/", "×", "|", "、", "，", "；", "＆", "／", "・"]);
const OPEN_BRACKETS = new Set(["(", "[", "（", "［"]);
const BRACKETS = new Set(["(", "[", "（", "［", ")", "]", "）", "］"]);
const CLOSE_BRACKETS = new Set([")", "]", "）", "］"]);

const isSeparator = (c: string | undefined) => !!c && SEPARATORS.has(c);
const isAlnum = (c: string | undefined) => !!c && /[\p{L}\p{N}]/u.test(c);
const prevChar = (s: string, at: number) => {
  const chars = [...s.slice(0, at)];
  return chars[chars.length - 1];
};
const nextChar = (s: string, at: number) => [...s.slice(at)][0];
const markerBeforeOk = (s: string, at: number) => at === 0 || !isAlnum(prevChar(s, at));
const markerAfterOk = (s: string, end: number, dotted: boolean) => dotted || end >= s.length || !isAlnum(nextChar(s, end));

function startsWithFeatMarker(s: string): boolean {
  return FEAT_MARKERS.some(
    (m) => s.length >= m.length && s.slice(0, m.length).toLowerCase() === m && markerAfterOk(s, m.length, m.endsWith(".")),
  );
}

function endsWithFeatMarker(s: string): boolean {
  return FEAT_MARKERS.some(
    (m) =>
      s.length >= m.length &&
      s.slice(s.length - m.length).toLowerCase() === m &&
      markerBeforeOk(s, s.length - m.length),
  );
}

function findFeatMarker(s: string, from: number): [number, number] | null {
  for (let i = 0; i < s.length; ) {
    const ch = String.fromCodePoint(s.codePointAt(i)!);
    if (i >= from && markerBeforeOk(s, i)) {
      for (const m of FEAT_MARKERS) {
        const end = i + m.length;
        if (end > s.length) continue;
        if (s.slice(i, end).toLowerCase() === m && markerAfterOk(s, end, m.endsWith("."))) return [i, end];
      }
    }
    i += ch.length;
  }
  return null;
}

function matchAlbumArtist(s: string, at: number, aa: string, aaLower: string): number | null {
  const end = at + aa.length;
  if (end > s.length || s.slice(at, end).toLowerCase() !== aaLower) return null;
  const left = s.slice(0, at).trimEnd();
  const leftOk =
    !left ||
    isSeparator(prevChar(left, left.length)) ||
    endsWithFeatMarker(left) ||
    left.endsWith("(") ||
    left.endsWith("[");
  if (!leftOk) return null;
  const right = s.slice(end).trimStart();
  const rightOk =
    !right ||
    isSeparator(nextChar(right, 0)) ||
    startsWithFeatMarker(right) ||
    right.startsWith(")") ||
    right.startsWith("]");
  return rightOk ? end : null;
}

/** アルバムアーティスト名 (& を含むこともある) を 1 つの塊として取り除く */
function stripAlbumArtist(artist: string, aa: string): string {
  const trimmed = aa.trim();
  if (!trimmed) return artist;
  const lower = trimmed.toLowerCase();
  let out = "";
  for (let i = 0; i < artist.length; ) {
    const end = matchAlbumArtist(artist, i, trimmed, lower);
    if (end !== null) {
      // Prefer dropping the separator before the album artist, preserving the one after it
      // (e.g. "Guest One, Album Artist & Guest Two" → "Guest One & Guest Two").
      const trimmedOut = out.trimEnd();
      const last = trimmedOut.slice(-1);
      if (isSeparator(last)) {
        out = trimmedOut.slice(0, -1).trimEnd();
        i = end;
        continue;
      }
      let next = end;
      while (next < artist.length && /\s/.test(artist[next])) next++;
      if (next < artist.length && isSeparator(artist[next])) {
        next++;
        while (next < artist.length && /\s/.test(artist[next])) next++;
      }
      i = next;
      continue;
    }
    const ch = String.fromCodePoint(artist.codePointAt(i)!);
    out += ch;
    i += ch.length;
  }
  return out;
}

function cleanBase(s: string): string {
  let t = s.trim();
  while (t && OPEN_BRACKETS.has(t.slice(-1))) t = t.slice(0, -1).trimEnd();
  return t;
}

function cleanFeatPiece(s: string): string {
  let t = s.trim();
  for (;;) {
    const before = t;
    t = t.trim();
    if (t && BRACKETS.has(t.slice(-1))) t = t.slice(0, -1);
    if (t && CLOSE_BRACKETS.has(t[0])) t = t.slice(1);
    if (t === before) break;
  }
  return t;
}

function cleanName(s: string): string {
  return s.trim().split(/\s+/).filter(Boolean).join(" ");
}

function pushName(out: string[], s: string) {
  const n = cleanName(s);
  if (n) out.push(n);
}

function splitSeparators(s: string): string[] {
  const out: string[] = [];
  let cur = "";
  for (const ch of s) {
    if (isSeparator(ch)) {
      pushName(out, cur);
      cur = "";
    } else {
      cur += ch;
    }
  }
  pushName(out, cur);
  return out;
}

function addUnique(out: string[], name: string, skip?: string) {
  const n = cleanName(name);
  if (!n) return;
  const key = n.toLowerCase();
  if (skip !== undefined && cleanName(skip).toLowerCase() === key) return;
  if (out.some((x) => x.toLowerCase() === key)) return;
  out.push(n);
}

function parseArtist(artist: string, aa: string): { base: string[]; feat: string[] } {
  const rest = stripAlbumArtist(artist, aa);
  const baseChunks: string[] = [];
  const featChunks: string[] = [];
  let pos = 0;
  let first = true;
  for (;;) {
    const m = findFeatMarker(rest, pos);
    if (!m) break;
    if (first) {
      baseChunks.push(cleanBase(rest.slice(0, m[0])));
      first = false;
    } else {
      featChunks.push(cleanFeatPiece(rest.slice(pos, m[0])));
    }
    pos = m[1];
  }
  if (first) baseChunks.push(rest);
  else featChunks.push(cleanFeatPiece(rest.slice(pos)));
  return {
    base: baseChunks.flatMap(splitSeparators),
    feat: featChunks.flatMap(splitSeparators),
  };
}

function parseTitleFeat(title: string): [string, string[]] {
  const chunks: string[] = [];
  let pos = 0;
  let first = true;
  let main = title;
  for (;;) {
    const m = findFeatMarker(title, pos);
    if (!m) break;
    if (first) {
      main = cleanBase(title.slice(0, m[0]));
      first = false;
    } else {
      chunks.push(cleanFeatPiece(title.slice(pos, m[0])));
    }
    pos = m[1];
  }
  if (first) return [main, []];
  chunks.push(cleanFeatPiece(title.slice(pos)));
  return [main, chunks.flatMap(splitSeparators)];
}

/** 曲名の照合用の形。feat の区切りと括弧の違いをそろえる (Rust の media::title_match_key と同じ) */
export function titleMatchKey(title: string): string {
  const [main, feats] = parseTitleFeat(title);
  return feats.length ? `${main} (feat. ${feats.join(", ")})` : title;
}

/** 変換後のタグ (曲名・アーティスト)。アルバムアーティストが無ければ null */
export function convertAlbumArtistTags(
  title: string,
  artist: string,
  albumArtist: string,
): { title: string; artist: string } | null {
  const aa = albumArtist.trim();
  if (!aa) return null;
  const parsed = parseArtist(artist, aa);
  const newFeats: string[] = [];
  for (const name of [...parsed.base, ...parsed.feat]) addUnique(newFeats, name, aa);
  let outTitle = title;
  if (newFeats.length) {
    const [main, existing] = parseTitleFeat(outTitle);
    const feats: string[] = [];
    for (const name of [...existing, ...newFeats]) addUnique(feats, name);
    const next = `${main} (feat. ${feats.join(", ")})`;
    if (next !== outTitle) outTitle = next;
  }
  return { title: outTitle, artist: aa };
}
