// 転送時の「アルバムアーティストをアーティストに変換する」と同じ規則。
// PC の曲が iPod の上で変換後のタグになっているかを「On iPod」の判定でも見られるよう、
// Rust の media::convert_album_artist と同じヒューリスティックを画面側にも持つ

const STRONG_FEAT_MARKERS = [
  "en collaboration avec",
  "con la colaboración de",
  "con la colaboracion de",
  "con la participación de",
  "con la participacion de",
  "com a participação de",
  "com a participacao de",
  "com participação de",
  "com participacao de",
  "em parceria com",
  "im duett mit",
  "en duo avec",
  "en featuring",
  "de la mano de",
  "junto con",
  "junto a",
  "insieme a",
  "совместно с",
  "при участии",
  "с участием",
  "featuring",
  "feat.",
  "feat",
  "ft.",
  "ft",
  "フィーチャリング",
  "フューチャリング",
  "フィーチャー",
  "피처링",
  "피쳐링",
  "F/",
  "avec",
];
const WEAK_FEAT_MARKERS = ["with", "con", "com", "mit", "med", "met"];
const SEPARATORS = new Set([",", ";", "&", "/", "×", "|", "、", "，", "；", "＆", "／", "・", "与", "與"]);
const WORD_SEPARATORS = ["and", "und", "och", "og", "et", "y", "e"];
const OPEN_BRACKETS = new Set(["(", "[", "（", "［"]);
const BRACKETS = new Set(["(", "[", "（", "［", ")", "]", "）", "］"]);
const CLOSE_BRACKETS = new Set([")", "]", "）", "］"]);

const isSeparator = (c: string | undefined) => !!c && SEPARATORS.has(c);
const isAlnum = (c: string | undefined) => !!c && /[\p{L}\p{N}]/u.test(c);
const isWhitespace = (c: string | undefined) => !!c && /\s/.test(c);
const prevChar = (s: string, at: number) => {
  const chars = [...s.slice(0, at)];
  return chars[chars.length - 1];
};
const nextChar = (s: string, at: number) => [...s.slice(at)][0];

const startsAsciiAlnum = (m: string) => /^[A-Za-z0-9]/.test(m);
const markerBeforeOk = (s: string, at: number, m: string) =>
  !startsAsciiAlnum(m) || at === 0 || !isAlnum(prevChar(s, at));
const markerAfterOk = (s: string, end: number, m: string) =>
  !startsAsciiAlnum(m) || m.endsWith(".") || m.endsWith("/") || end >= s.length || !isAlnum(nextChar(s, end));

function markerAt(s: string, at: number, m: string): number | null {
  const end = at + m.length;
  if (end > s.length) return null;
  if (s.slice(at, end).toLowerCase() !== m.toLowerCase()) return null;
  return markerBeforeOk(s, at, m) && markerAfterOk(s, end, m) ? end : null;
}

function matchesAnyMarker(s: string, at: number, markers: string[]): number | null {
  for (const m of markers) {
    const end = markerAt(s, at, m);
    if (end !== null) return end;
  }
  return null;
}

function startsWithFeatMarker(s: string): boolean {
  return matchesAnyMarker(s, 0, STRONG_FEAT_MARKERS) !== null || matchesAnyMarker(s, 0, WEAK_FEAT_MARKERS) !== null;
}

function endsWithFeatMarker(s: string): boolean {
  return [...STRONG_FEAT_MARKERS, ...WEAK_FEAT_MARKERS].some((m) => {
    if (s.length < m.length) return false;
    const start = s.length - m.length;
    return s.slice(start).toLowerCase() === m.toLowerCase() && markerBeforeOk(s, start, m);
  });
}

function insideBrackets(s: string, at: number): boolean {
  let depth = 0;
  for (const ch of s.slice(0, at)) {
    if (ch === "(" || ch === "[" || ch === "（" || ch === "［") depth++;
    else if (ch === ")" || ch === "]" || ch === "）" || ch === "］") depth = Math.max(0, depth - 1);
  }
  return depth > 0;
}

type WeakMode = "brackets" | "any";

function findFeatMarker(s: string, from: number, weak: WeakMode): [number, number] | null {
  for (let i = 0; i < s.length; ) {
    const ch = String.fromCodePoint(s.codePointAt(i)!);
    if (i >= from) {
      const strong = matchesAnyMarker(s, i, STRONG_FEAT_MARKERS);
      if (strong !== null) return [i, strong];
      const weakOk = weak === "any" || insideBrackets(s, i);
      if (weakOk) {
        const found = matchesAnyMarker(s, i, WEAK_FEAT_MARKERS);
        if (found !== null) return [i, found];
      }
    }
    i += ch.length;
  }
  return null;
}

function wordSeparatorEnd(s: string, at: number): number | null {
  if (at === 0 || !isWhitespace(s[at - 1])) return null;
  for (const w of WORD_SEPARATORS) {
    const end = at + w.length;
    if (end > s.length) continue;
    if (s.slice(at, end).toLowerCase() === w && isWhitespace(s[end])) return end;
  }
  return null;
}

function separatorEndAt(s: string, at: number): number | null {
  const ch = String.fromCodePoint(s.codePointAt(at)!);
  if (isSeparator(ch)) return at + ch.length;
  return wordSeparatorEnd(s, at);
}

function startsWithSeparator(s: string): boolean {
  if (isSeparator(nextChar(s, 0))) return true;
  return WORD_SEPARATORS.some(
    (w) => s.length > w.length && s.slice(0, w.length).toLowerCase() === w && isWhitespace(s[w.length]),
  );
}

function endsWithSeparator(s: string): boolean {
  const t = s.trimEnd();
  if (isSeparator(prevChar(t, t.length))) return true;
  return WORD_SEPARATORS.some((w) => {
    if (t.length <= w.length) return false;
    const start = t.length - w.length;
    return t.slice(start).toLowerCase() === w && isWhitespace(t[start - 1]);
  });
}

function popTrailingSeparator(out: string): string {
  const trimmed = out.trimEnd();
  if (!trimmed) return out;
  const last = trimmed.slice(-1);
  if (isSeparator(last)) {
    let cut = trimmed.length - last.length;
    while (cut > 0 && isWhitespace(out[cut - 1])) cut--;
    return out.slice(0, cut);
  }
  for (const w of WORD_SEPARATORS) {
    if (trimmed.length <= w.length) continue;
    const start = trimmed.length - w.length;
    if (trimmed.slice(start).toLowerCase() === w && isWhitespace(trimmed[start - 1])) {
      let cut = start;
      while (cut > 0 && isWhitespace(out[cut - 1])) cut--;
      return out.slice(0, cut);
    }
  }
  return out;
}

function skipSeparatorWord(s: string, at: number): number | null {
  for (const w of WORD_SEPARATORS) {
    const end = at + w.length;
    if (end > s.length) continue;
    if (s.slice(at, end).toLowerCase() === w && isWhitespace(s[end])) return end;
  }
  return null;
}

function matchAlbumArtist(s: string, at: number, aa: string, aaLower: string): number | null {
  const end = at + aa.length;
  if (end > s.length || s.slice(at, end).toLowerCase() !== aaLower) return null;
  const left = s.slice(0, at).trimEnd();
  const leftOk = !left || endsWithSeparator(left) || endsWithFeatMarker(left) || left.endsWith("(") || left.endsWith("[");
  if (!leftOk) return null;
  const right = s.slice(end).trimStart();
  const rightOk =
    !right || startsWithSeparator(right) || startsWithFeatMarker(right) || right.startsWith(")") || right.startsWith("]");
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
      if (endsWithSeparator(out)) {
        out = popTrailingSeparator(out);
        i = end;
        continue;
      }
      let next = end;
      while (next < artist.length && isWhitespace(artist[next])) next++;
      if (next < artist.length && isSeparator(artist[next])) {
        next++;
      } else {
        const wordEnd = skipSeparatorWord(artist, next);
        if (wordEnd !== null) next = wordEnd;
      }
      while (next < artist.length && isWhitespace(artist[next])) next++;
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

function splitSeparators(s: string): string[] {
  const out: string[] = [];
  const push = (end: number, start: number) => {
    const n = cleanName(s.slice(start, end));
    if (n) out.push(n);
  };
  let start = 0;
  let i = 0;
  while (i < s.length) {
    const end = separatorEndAt(s, i);
    if (end !== null) {
      push(i, start);
      i = end;
      start = i;
    } else {
      const ch = String.fromCodePoint(s.codePointAt(i)!);
      i += ch.length;
    }
  }
  push(s.length, start);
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
    const m = findFeatMarker(rest, pos, "any");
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
    const m = findFeatMarker(title, pos, "brackets");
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

/** 変換後のタグ (曲名・アーティスト)。アルバムアーティストが無ければ null。
 * コンピレーションの曲は Rust 側の変換と同じくそのまま (null) */
export function convertAlbumArtistTags(
  title: string,
  artist: string,
  albumArtist: string,
  compilation = false,
): { title: string; artist: string } | null {
  if (compilation) return null;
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
