// 表示の大きさと外観 (ライト / ダーク)

import { t as tr } from "../i18n";
import { getCurrentWebview, getCurrentWindow } from "../infra/tauri";
import { $ } from "../app/state";
import { getStored, setStored } from "../infra/prefs";
import { dismissToast } from "./feedback";
import { esc } from "./dom";
import {
  ACCENT_VARS,
  ACCENTS,
  DEFAULT_ACCENT,
  DEFAULT_SURFACE,
  SURFACE_VARS,
  SURFACES,
  accentSeed,
  accentVars,
  surfaceVars,
} from "../domain/palette";

/** 画面の拡大率 (ブラウザと同じ刻み)。Ctrl/⌘ + プラス・マイナスで変え、0 で 100% に戻す */
const ZOOM_STEPS = [0.5, 0.67, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2];

function zoomPref(): number {
  const v = Number(getStored("zoom"));
  return ZOOM_STEPS.includes(v) ? v : 1;
}

export function applyZoom() {
  getCurrentWebview().setZoom(zoomPref()).catch(() => undefined);
}

/** dir: 1 = 拡大, -1 = 縮小, 0 = 100% に戻す。設定の画面から変えたときは、数字がその場に出るので通知を出さない */
export function changeZoom(dir: 1 | -1 | 0, notify = true) {
  const i = ZOOM_STEPS.indexOf(zoomPref());
  const next = dir === 0 ? 1 : ZOOM_STEPS[Math.min(ZOOM_STEPS.length - 1, Math.max(0, i + dir))];
  setStored("zoom", next === 1 ? null : String(next));
  applyZoom();
  renderZoomSetting();
  if (notify) showZoomToast(tr("表示の大きさ: {a}%", { a: Math.round(next * 100) }));
}

/** 設定の「外観」の表示の大きさの欄 (開いていれば)。キーで変えたときも書き直す */
export function renderZoomSetting() {
  const v = zoomPref();
  const value = document.getElementById("set-zoom-value");
  if (!value) return;
  value.textContent = `${Math.round(v * 100)}%`;
  document.querySelector<HTMLButtonElement>("#set-zoom-out")!.disabled = v === ZOOM_STEPS[0];
  document.querySelector<HTMLButtonElement>("#set-zoom-in")!.disabled = v === ZOOM_STEPS[ZOOM_STEPS.length - 1];
  document.querySelector<HTMLButtonElement>("#set-zoom-reset")!.disabled = v === 1;
}

/** 拡大率の通知。出ている間に続けて変えたら、新しく出さずに数値だけ書き換えて表示時間を延ばす */
let zoomToast: { el: HTMLElement; timer: number } | null = null;
function showZoomToast(msg: string) {
  if (zoomToast && zoomToast.el.isConnected && !zoomToast.el.classList.contains("leaving")) {
    clearTimeout(zoomToast.timer);
    zoomToast.el.textContent = msg;
  } else {
    const el = document.createElement("div");
    el.className = "toast";
    el.textContent = msg;
    $("toast-root").appendChild(el);
    zoomToast = { el, timer: 0 };
  }
  const el = zoomToast.el;
  zoomToast.timer = window.setTimeout(() => dismissToast(el), 2000);
}

/** 拡大・縮小のキー。設定画面やモーダルの中でも効かせるので、ほかのショートカットより先に見る */
export function onZoomKey(e: KeyboardEvent) {
  if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
  // US 配列は = (Shift で +)、JIS 配列は ; (Shift で +)。テンキーの + / - も同じ key になる
  const dir = ["+", "=", ";"].includes(e.key) ? 1 : ["-", "_"].includes(e.key) ? -1 : e.key === "0" ? 0 : null;
  if (dir === null) return;
  e.preventDefault();
  e.stopPropagation();
  changeZoom(dir);
}

/** 外観: "system" (OS に合わせる) / "light" / "dark" */
export type Theme = "system" | "light" | "dark";

export function themePref(): Theme {
  const v = getStored("theme");
  return v === "light" || v === "dark" ? v : "system";
}

/** 画面の色 (CSS の data-theme) と、ウィンドウのタイトルバーの色をそろえる */
export function applyTheme() {
  const t = themePref();
  if (t === "system") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = t;
  getCurrentWindow()
    .setTheme(t === "system" ? null : t)
    .catch(() => null);
  if (!watchingScheme) {
    watchingScheme = true;
    // 「システムに合わせる」のとき、OS がライト / ダークを切り替えたら色を作り直す
    matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => {
      applyPalette();
      renderPaletteSettings();
    });
  }
  applyPalette();
}
let watchingScheme = false;

/** アクセントカラー: 見本の id か #rrggbb (自分で選んだ色) */
export function accentPref(): string {
  return getStored("accent") ?? DEFAULT_ACCENT;
}

export function surfacePref(): string {
  const v = getStored("surface");
  return SURFACES.some((s) => s.id === v) ? v! : DEFAULT_SURFACE;
}

/** 今のライト / ダークの標準の色 (見本を描くのに使う) */
let base: { dark: boolean; colors: Record<string, string> } = { dark: false, colors: {} };

/** 既定 (青・標準) なら style.css の色のまま。ほかを選んでいれば CSS 変数を上書きする。preview は保存前の色 */
export function applyPalette(preview?: string) {
  const root = document.documentElement;
  for (const [name] of SURFACE_VARS) root.style.removeProperty(name);
  for (const name of ACCENT_VARS) root.style.removeProperty(name);
  const cs = getComputedStyle(root);
  const names = [...SURFACE_VARS.map(([n]) => n), "--accent"];
  base = {
    dark: cs.colorScheme.includes("dark"),
    colors: Object.fromEntries(names.map((n) => [n, cs.getPropertyValue(n).trim()])),
  };
  const vars = surfaceVars(surfacePref(), base.dark, base.colors);
  const seed = accentSeed(preview ?? accentPref());
  if (seed) Object.assign(vars, accentVars(seed, base.dark, vars["--panel"] ?? base.colors["--panel"]));
  for (const [name, value] of Object.entries(vars)) root.style.setProperty(name, value);
}

/** 設定の「外観」のアクセントカラーと背景の見本 (開いていれば)。ライト / ダークが変わったら描き直す */
export function renderPaletteSettings() {
  const accentBox = document.getElementById("set-accent");
  const surfaceBox = document.getElementById("set-surface");
  if (!accentBox || !surfaceBox) return;
  const current = accentPref();
  const custom = current.startsWith("#") ? current : null;
  const surface = surfaceVars(surfacePref(), base.dark, base.colors);
  const panel = surface["--panel"] ?? base.colors["--panel"];
  accentBox.innerHTML =
    ACCENTS.map((a) => {
      const color = a.id === DEFAULT_ACCENT ? base.colors["--accent"] : accentVars(a.seed, base.dark, panel)["--accent"];
      return `<label class="swatch" title="${esc(tr(a.name))}"><input type="radio" name="set-accent" value="${a.id}" aria-label="${esc(tr(a.name))}" ${a.id === current ? "checked" : ""}><span style="background:${color}"></span></label>`;
    }).join("") +
    `<label class="swatch swatch-custom${custom ? " on" : ""}" title="${esc(tr("カスタム"))}"><input type="color" id="set-accent-color" aria-label="${esc(tr("カスタム"))}" value="${custom ?? "#2f6fe4"}"><span${custom ? ` style="background:${custom}"` : ""}></span></label>`;
  surfaceBox.innerHTML = SURFACES.map((s) => {
    const c = { ...base.colors, ...surfaceVars(s.id, base.dark, base.colors) };
    return `<label class="surface-item"><input type="radio" name="set-surface" value="${s.id}" ${s.id === surfacePref() ? "checked" : ""}><span class="surface-swatch" style="--sw-side:${c["--sidebar"]};--sw-bg:${c["--bg"]};--sw-panel:${c["--panel"]};--sw-border:${c["--border"]}"></span><span class="surface-name">${esc(tr(s.name))}</span></label>`;
  }).join("");
}

/** 設定の「外観」の色の欄の操作 (中身は描き直すので、外の箱で受ける) */
export function bindPaletteSettings(root: HTMLElement) {
  const accentBox = root.querySelector<HTMLElement>("#set-accent")!;
  accentBox.addEventListener("change", (e) => {
    const input = e.target as HTMLInputElement;
    setStored("accent", input.type === "color" ? input.value : input.value === DEFAULT_ACCENT ? null : input.value);
    applyPalette();
    renderPaletteSettings();
  });
  // 色を選んでいる間は、保存せずに画面だけ変える
  accentBox.addEventListener("input", (e) => {
    const input = e.target as HTMLInputElement;
    if (input.type === "color") applyPalette(input.value);
  });
  root.querySelector<HTMLElement>("#set-surface")!.addEventListener("change", (e) => {
    const v = (e.target as HTMLInputElement).value;
    setStored("surface", v === DEFAULT_SURFACE ? null : v);
    applyPalette();
    renderPaletteSettings();
  });
  renderPaletteSettings();
}
