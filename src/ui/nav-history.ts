// 戻る: 表示を移る前の場所 (サイドバーで開いた一覧・表示の形・開いたアルバム・アーティスト・並べ方・検索・スクロール) を覚えて戻す

import { t as tr } from "../i18n";
import { $, state } from "../app/state";
import type { Layout } from "../app/state";
import { setStored } from "../infra/prefs";
import { openAlbum } from "./album-grid";
import { renderAll } from "./render";
import { renderRows } from "./rows";
import { selectView } from "./sidebar";

interface Place {
  view: string;
  layout: Layout;
  openAlbum: string | null;
  artist: string | null;
  sort: typeof state.sort;
  search: string;
  top: number;
  gridTop: number;
}

/** 戻る先 (古い順)。多くなったら古いものから捨てる */
const back: Place[] = [];
const MAX = 50;
/** 戻している途中・ひとまとまりで移る途中は、途中の移動を覚えない */
let quiet = 0;

function here(): Place {
  return {
    view: state.view,
    layout: state.layout,
    openAlbum: state.openAlbum,
    artist: state.artist,
    sort: { ...state.sort },
    search: state.search,
    top: $("tbody").scrollTop,
    gridTop: $("album-grid").scrollTop,
  };
}

function samePlace(a: Place, b: Place): boolean {
  return a.view === b.view && a.layout === b.layout && a.openAlbum === b.openAlbum && a.artist === b.artist && a.search === b.search;
}

/** 今の場所を戻る先に積む。移る直前に呼ぶ */
export function rememberPlace() {
  if (quiet) return;
  const p = here();
  const last = back[back.length - 1];
  if (last && samePlace(last, p)) return;
  back.push(p);
  if (back.length > MAX) back.shift();
}

/** `fn` の中の移動は 1 回の移動として覚える (先に今の場所を積む) */
export function navigate(fn: () => void) {
  rememberPlace();
  withoutHistory(fn);
}

/** その一覧がまだあるか (プレイリストを消した・iPod を外した・PC のフォルダを外した) */
function viewExists(v: string): boolean {
  return [...document.querySelectorAll<HTMLElement>(".side-item[data-view]")].some((el) => el.dataset.view === v);
}

/** `fn` の中の移動を覚えない (起動したときに開く一覧など) */
export function withoutHistory(fn: () => void) {
  quiet++;
  try {
    fn();
  } finally {
    quiet--;
  }
}

export function goBack() {
  if (state.reorder || state.settingsOpen || document.querySelector(".modal")) return;
  const p = back.pop();
  // 戻る先が無いときに開いているアルバムは、アルバムの一覧へ
  if (!p) {
    if (albumOpen()) withoutHistory(() => void openAlbum(null));
    return;
  }
  withoutHistory(() => {
    if (state.search !== p.search) {
      state.search = p.search;
      $<HTMLInputElement>("search").value = p.search;
    }
    if (state.view !== p.view) selectView(p.view);
    if (state.layout !== p.layout) setStored("layout", p.layout);
    state.layout = p.layout;
    state.openAlbum = p.openAlbum;
    state.artist = p.artist;
    state.sort = p.sort;
    state.gridFocus = -1;
    state.selected.clear();
    state.anchor = -1;
    state.focused = null;
    renderAll();
    $("tbody").scrollTop = p.top;
    $("album-grid").scrollTop = p.gridTop;
    renderRows();
  });
}

function albumOpen(): boolean {
  return state.layout === "albums" && state.openAlbum !== null;
}

/** 見出しの左の戻るボタン。戻る先があるときだけ見せる */
export function renderBackButton() {
  // 無くなった一覧 (消したプレイリスト・外した iPod や PC のフォルダ) へは戻らない
  for (let i = back.length - 1; i >= 0; i--) if (!viewExists(back[i].view)) back.splice(i, 1);
  const b = $<HTMLButtonElement>("btn-nav-back");
  // 戻れないときも場所は空けておく (出し入れで見出しが左右に動かないように)
  b.disabled = !(back.length || albumOpen()) || !!state.reorder;
  const label = navigator.userAgent.includes("Mac") ? tr("戻る (⌘ [)") : tr("戻る (Alt + ←)");
  b.title = label;
  b.setAttribute("aria-label", tr("戻る"));
}
