// 動画と写真の状態 (iPod から読んだ一覧・PC の登録フォルダの一覧・表示中のアルバム・選んだもの) と、読み込み

import { invoke, listen } from "../infra/tauri";
import { state } from "./state";
import { videoInNode } from "../domain/visual";
import type { PhotoAlbum, PhotoLibrary, VideoNode, VideoView } from "../domain/visual";
import { getStored } from "../infra/prefs";

/** 開いているアルバム・ビデオの選ぶところは、iPod と PC のフォルダごとに別々に覚える (行き来しても戻る) */
type Nav = { album: string | null; videoNode: VideoNode };
const nav = {
  ipod: { album: null, videoNode: "" } as Nav,
  /** PC の表示 ("pcv:<フォルダ>" など) → 選んでいるところ */
  pc: new Map<string, Nav>(),
};
function navNow(): Nav {
  if (!isPcVisual()) return nav.ipod;
  let n = nav.pc.get(state.view);
  if (!n) nav.pc.set(state.view, (n = { album: null, videoNode: "" }));
  return n;
}
/** iPod の画面のアルバム・ビデオの選ぶところ (PC の画面を出しているときに iPod の画面へ移るとき) */
export const ipodNav = () => nav.ipod;

export const vis = {
  /** iPod の動画 (まだ読んでいなければ null) */
  videos: null as VideoView[] | null,
  /** iPod の写真とアルバム (まだ読んでいなければ null) */
  photos: null as PhotoLibrary | null,
  /** 写真の表示で選んでいるアルバム (null = すべての写真)。表示中の画面 (iPod / PC) のもの */
  get album(): string | null {
    return navNow().album;
  },
  set album(v: string | null) {
    navNow().album = v;
  },
  /** ビデオの表示で左の一覧から選んでいるところ ("" = すべてのビデオ)。表示中の画面 (iPod / PC) のもの */
  get videoNode(): VideoNode {
    return navNow().videoNode;
  },
  set videoNode(v: VideoNode) {
    navNow().videoNode = v;
  },
  /** 一覧でチェックしたもの (表示中の画面の中だけ) */
  selected: new Set<string>(),
  /** Shift で範囲を選ぶときの起点 */
  anchor: null as string | null,
  /** 起点を置いたときのチェック (Shift での範囲チェックは、これに範囲を足したもの。曲の一覧と同じ) */
  checkBase: new Set<string>(),
  /** カーソル (クリックしたもの。チェックとは別) */
  focused: null as string | null,
  /** 読み込み中 */
  loadingVideos: false,
  loadingPhotos: false,
  /** 読んだ iPod (別の iPod・モードに替わったら読み直す) */
  loadedFor: "",
};

export const VIDEO_VIEW = "videos";
export const PHOTO_VIEW = "photos";
/** PC の登録フォルダの動画・写真の表示 ("pcv:<フォルダ>"。フォルダが空なら登録フォルダすべて) */
export const PC_VIDEO = "pcv:";
export const PC_PHOTO = "pcp:";

export function isVideoView(): boolean {
  return state.view === VIDEO_VIEW || state.view.startsWith(PC_VIDEO);
}
export function isPhotoView(): boolean {
  return state.view === PHOTO_VIEW || state.view.startsWith(PC_PHOTO);
}
/** 曲の一覧の代わりに動画か写真を出している (iPod か PC) */
export function isVisualView(): boolean {
  return isVideoView() || isPhotoView();
}
/** PC の登録フォルダの動画・写真を出している (見て・再生して・iPod に送るだけ) */
export function isPcVisual(): boolean {
  return state.view.startsWith(PC_VIDEO) || state.view.startsWith(PC_PHOTO);
}
/** 表示中の PC の動画・写真のフォルダ (「すべて」なら登録フォルダ全部) */
export function pcVisualFolders(): string[] {
  if (!isPcVisual()) return [];
  const f = state.view.slice(PC_VIDEO.length);
  return f ? [f] : state.pc.folders;
}
/** 1 つのフォルダを表示中ならその場所 (「すべて」では null) */
export function pcVisualFolder(): string | null {
  return isPcVisual() ? state.view.slice(PC_VIDEO.length) || null : null;
}

function deviceKey(): string {
  const s = state.snap;
  return s ? `${s.device.root}|${s.mode}` : "";
}

/** iPod が替わったら (閉じた・別の iPod・モードの切り替え) 一覧を捨てる。替わっていれば true */
export function resetVisualIfChanged(): boolean {
  const key = deviceKey();
  if (key === vis.loadedFor) return false;
  vis.loadedFor = key;
  vis.videos = null;
  vis.photos = null;
  nav.ipod.album = null;
  nav.ipod.videoNode = "";
  vis.selected.clear();
  vis.anchor = null;
  return true;
}

export async function loadVideos(): Promise<void> {
  if (!state.snap || vis.loadingVideos) return;
  vis.loadingVideos = true;
  const key = deviceKey();
  try {
    const list = await invoke<VideoView[]>("list_videos");
    if (key === deviceKey()) setVideos(list);
  } catch {
    if (key === deviceKey()) vis.videos = [];
  } finally {
    vis.loadingVideos = false;
  }
}

export async function loadPhotos(): Promise<void> {
  if (!state.snap || vis.loadingPhotos) return;
  vis.loadingPhotos = true;
  const key = deviceKey();
  try {
    const lib = await invoke<PhotoLibrary>("photo_library");
    if (key === deviceKey()) setPhotos(lib);
  } catch {
    if (key === deviceKey()) vis.photos = { photos: [], albums: [], supported: false };
  } finally {
    vis.loadingPhotos = false;
  }
}

/** 写真の一覧を入れ替える。iPod OS は保存のたびに ID が振り直され、Rockbox はフォルダの名前を変えると ID が変わるので、
 * 開いているアルバムは名前の道筋で探し直す (見つからなければ、見つかる一番深い親) */
export function setPhotos(lib: PhotoLibrary) {
  const n = nav.ipod;
  const path = n.album && vis.photos ? albumChain(n.album, vis.photos).map((a) => a.name) : [];
  vis.photos = lib;
  n.album = null;
  for (const name of path) {
    const next: PhotoAlbum | undefined = childAlbums(n.album, lib).find((a) => a.name === name);
    if (!next) break;
    n.album = next.id;
  }
  if (state.view === PHOTO_VIEW) {
    const ids = new Set(lib.photos.map((p) => p.id));
    for (const id of [...vis.selected]) if (!ids.has(id)) vis.selected.delete(id);
  }
}

export function setVideos(list: VideoView[]) {
  vis.videos = list;
  // 選んでいた番組・アーティストが無くなった (名前や種類を変えた・消した) ら、その種類へ (種類は空でも左に出ている)
  const n = nav.ipod;
  if (/^[as]:/.test(n.videoNode) && !list.some((v) => videoInNode(v, n.videoNode))) {
    n.videoNode = n.videoNode.startsWith("a:") ? "k:musicvideo" : "k:tvshow";
  }
  if (state.view === VIDEO_VIEW) {
    const ids = new Set(list.map((v) => v.id));
    for (const id of [...vis.selected]) if (!ids.has(id)) vis.selected.delete(id);
  }
}

/** 写真の見方: サムネイル (アルバムはフォルダ) / リスト (左にアルバムの一覧)。設定に覚える */
export function photoLayout(): "grid" | "list" {
  return getStored("photoLayout") === "list" ? "list" : "grid";
}

export function albumById(id: string | null, lib = photosNow()) {
  return id ? lib?.albums.find((a) => a.id === id) : undefined;
}

const albumCollator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

/** 写真の一覧ごとの、親 → 中のアルバム (名前の順)。一覧は届くたびに新しいものになるので、一覧ごとに 1 回作る */
const childIndex = new WeakMap<PhotoLibrary, Map<string | null, PhotoAlbum[]>>();

/** あるアルバムの中のアルバム (null = 一番上)。名前の順 */
export function childAlbums(parent: string | null, lib = photosNow()): PhotoAlbum[] {
  if (!lib) return [];
  let index = childIndex.get(lib);
  if (!index) {
    index = new Map();
    for (const a of lib.albums) {
      const k = a.parent ?? null;
      const list = index.get(k);
      if (list) list.push(a);
      else index.set(k, [a]);
    }
    for (const list of index.values()) list.sort((a, b) => albumCollator.compare(a.name, b.name));
    childIndex.set(lib, index);
  }
  return index.get(parent) ?? [];
}

/** アルバムの写真の ID。PC のフォルダは中のフォルダの写真も (フォルダの階層をそのままアルバムにしているので) */
const deepIds = new WeakMap<PhotoLibrary, Map<string, string[]>>();
export function albumPhotoIds(id: string, lib = photosNow()): string[] {
  const album = albumById(id, lib);
  if (!album || !lib) return [];
  if (!isPcVisual()) return album.photoIds;
  let memo = deepIds.get(lib);
  if (!memo) deepIds.set(lib, (memo = new Map()));
  const known = memo.get(id);
  if (known) return known;
  const out = [...album.photoIds];
  for (const c of childAlbums(id, lib)) out.push(...albumPhotoIds(c.id, lib));
  memo.set(id, out);
  return out;
}

/** 一番上からそのアルバムまでの道筋 */
export function albumChain(id: string, lib = photosNow()): PhotoAlbum[] {
  const out: PhotoAlbum[] = [];
  let a = albumById(id, lib);
  while (a && out.length < 64) {
    out.unshift(a);
    a = albumById(a.parent ?? null, lib);
  }
  return out;
}

/** アルバムの道筋の名前 ("旅行 / 2024") */
export function albumLabel(id: string): string {
  return albumChain(id)
    .map((a) => a.name)
    .join(" / ");
}

/** 写真の表示に出す写真 (選んでいるアルバムのもの。iPod は撮った順、PC はファイルの場所の順) */
export function photosShown() {
  const lib = photosNow();
  if (!lib) return [];
  if (!vis.album) return isPcVisual() ? lib.photos : [...lib.photos].sort((a, b) => a.date - b.date);
  const byId = new Map(lib.photos.map((p) => [p.id, p]));
  return albumPhotoIds(vis.album, lib)
    .map((id) => byId.get(id))
    .filter((p) => !!p);
}

// ---------------- PC の登録フォルダの動画と写真 ----------------

export interface PcMediaCount {
  videos: number;
  photos: number;
  /** 曲の候補の数 (タグを読む前) */
  audio: number;
}

export const pcVis = {
  /** フォルダ → 動画・写真・曲の数 (曲の読み込みのフォルダの走査で分かる) */
  counts: new Map<string, PcMediaCount>(),
  /** フォルダ → 動画 / 写真 (読んでいなければ無い) */
  videos: new Map<string, VideoView[]>(),
  photos: new Map<string, PhotoLibrary>(),
  /** 動画の情報を読み終えたフォルダ (読み終えるまでは長さが 0 の動画がある) */
  videosDone: new Set<string>(),
  /** 読み直す写真の一覧 (フォルダを読み直した) */
  photosStale: new Set<string>(),
};

/** 走査で数が届いたら呼ぶ (今の一覧は出したまま、次に出すときに読み直す) */
export function setPcMediaCount(folder: string, c: PcMediaCount) {
  pcVis.counts.set(folder, c);
  pcVis.videosDone.delete(folder);
  pcVis.photosStale.add(folder);
}

/** 登録を外したフォルダを忘れる */
export function forgetPcMedia(folder: string) {
  pcVis.counts.delete(folder);
  pcVis.videos.delete(folder);
  pcVis.photos.delete(folder);
  pcVis.videosDone.delete(folder);
  pcVis.photosStale.delete(folder);
}

const loadingPcVideos = new Map<string, Promise<void>>();
const loadingPcPhotos = new Map<string, Promise<void>>();
let videoInfoListening: Promise<unknown> | null = null;

/** 読めた動画の情報を一覧に入れる (同じ ID を置き換える)。`changed` は描き直すために呼ぶ */
function mergePcVideos(folder: string, got: VideoView[]) {
  const list = pcVis.videos.get(folder);
  if (!list) return;
  const byId = new Map(got.map((v) => [v.id, v]));
  pcVis.videos.set(
    folder,
    list.map((v) => byId.get(v.id) ?? v),
  );
}

/**
 * フォルダの動画を読む: まずキャッシュとファイル名からすぐ出せる一覧、続けて読んでいない動画の情報 (読めた分から入れる)。
 * `changed` は一覧が変わるたびに呼ぶ
 */
export function loadPcVideos(folder: string, changed: () => void): Promise<void> {
  const running = loadingPcVideos.get(folder);
  if (running) return running;
  videoInfoListening ??= listen<{ folder: string; videos: VideoView[] }>("pc-video-info", (ev) => {
    mergePcVideos(ev.payload.folder, ev.payload.videos);
    pcVideoInfoChanged?.(ev.payload.folder);
  });
  const job = (async () => {
    await videoInfoListening;
    if (!pcVis.videos.has(folder)) {
      const quick = await invoke<VideoView[]>("cached_pc_videos", { path: folder }).catch(() => null);
      if (quick && !pcVis.videos.has(folder)) {
        pcVis.videos.set(folder, quick);
        changed();
      }
    }
    if (pcVis.videosDone.has(folder)) return;
    const full = await invoke<VideoView[]>("pc_videos", { path: folder }).catch(() => null);
    if (full) pcVis.videos.set(folder, full);
    else if (!pcVis.videos.has(folder)) pcVis.videos.set(folder, []);
    // 読めなかったときも読み終えたことにする (描き直すたびに読み直さない。フォルダを読み直せばまた読む)
    pcVis.videosDone.add(folder);
    changed();
  })().finally(() => loadingPcVideos.delete(folder));
  loadingPcVideos.set(folder, job);
  return job;
}

/** 読めた動画の情報が届いたときに呼ぶもの (画面が描き直す) */
let pcVideoInfoChanged: ((folder: string) => void) | null = null;
export function onPcVideoInfo(f: (folder: string) => void) {
  pcVideoInfoChanged = f;
}

export function loadPcPhotos(folder: string, changed: () => void): Promise<void> {
  const running = loadingPcPhotos.get(folder);
  if (running) return running;
  pcVis.photosStale.delete(folder);
  const job = (async () => {
    const lib = await invoke<PhotoLibrary>("pc_photos", { path: folder }).catch(() => null);
    if (lib || !pcVis.photos.has(folder)) pcVis.photos.set(folder, lib ?? { photos: [], albums: [], supported: true });
    changed();
  })().finally(() => loadingPcPhotos.delete(folder));
  loadingPcPhotos.set(folder, job);
  return job;
}

/** 表示中の画面の動画 (iPod の動画か、PC のフォルダの動画。まだ 1 つも読んでいなければ null) */
let mergedVideos: { parts: VideoView[][]; list: VideoView[] } | null = null;
export function videosNow(): VideoView[] | null {
  if (!isPcVisual()) return vis.videos;
  const parts = pcVisualFolders()
    .map((f) => pcVis.videos.get(f))
    .filter((l): l is VideoView[] => !!l);
  if (!parts.length) return null;
  if (parts.length === 1) return parts[0];
  // 「すべて」: 同じ部分の組み合わせならまとめ直さない (選択のたびに呼ばれるので)
  if (mergedVideos && mergedVideos.parts.length === parts.length && mergedVideos.parts.every((p, i) => p === parts[i])) return mergedVideos.list;
  const seen = new Set<string>();
  const list = parts.flat().filter((v) => !seen.has(v.id) && !!seen.add(v.id));
  mergedVideos = { parts, list };
  return list;
}

/**
 * 表示中の画面の写真 (iPod の写真か、PC のフォルダの写真)。PC の「すべて」は、登録フォルダごとのアルバムの下に
 * そのフォルダのアルバムを並べる (フォルダの直下の写真はフォルダのアルバムに入る)
 */
let mergedPhotos: { parts: PhotoLibrary[]; lib: PhotoLibrary } | null = null;
export function photosNow(): PhotoLibrary | null {
  if (!isPcVisual()) return vis.photos;
  const folders = pcVisualFolders();
  const parts = folders.map((f) => pcVis.photos.get(f)).filter((l): l is PhotoLibrary => !!l);
  if (!parts.length) return null;
  if (pcVisualFolder()) return parts[0];
  if (mergedPhotos && mergedPhotos.parts.length === parts.length && mergedPhotos.parts.every((p, i) => p === parts[i])) return mergedPhotos.lib;
  const seen = new Set<string>();
  const lib: PhotoLibrary = { photos: [], albums: [], supported: true };
  for (const f of folders) {
    const part = pcVis.photos.get(f);
    if (!part || !part.photos.length) continue;
    const root = `pcd:${f}`;
    const inAlbum = new Set(part.albums.flatMap((a) => a.photoIds));
    const name = f.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || f;
    lib.albums.push({ id: root, name, photoIds: part.photos.filter((p) => !inAlbum.has(p.id)).map((p) => p.id) });
    for (const a of part.albums) lib.albums.push(a.parent ? a : { ...a, parent: root });
    for (const p of part.photos) if (!seen.has(p.id) && seen.add(p.id)) lib.photos.push(p);
  }
  mergedPhotos = { parts, lib };
  return lib;
}
