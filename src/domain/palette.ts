// 外観の色 (アクセントカラーと背景の色合い)。既定 (青・標準) は style.css の色をそのまま使い、
// ほかを選んだときだけ、ここで作った値で CSS 変数を上書きする

import { contrast, hexToOklch, oklchToHex, type Oklch } from "./color";

export const DEFAULT_ACCENT = "blue";
export const DEFAULT_SURFACE = "standard";

/** アクセントカラーの見本。色相と鮮やかさだけを決め、明るさはライト / ダークごとに読める濃さにする */
export const ACCENTS: { id: string; name: string; seed: Oklch }[] = [
  { id: "blue", name: "ブルー", seed: { l: 0.567, c: 0.19, h: 261 } },
  { id: "indigo", name: "インディゴ", seed: { l: 0.567, c: 0.19, h: 280 } },
  { id: "purple", name: "パープル", seed: { l: 0.567, c: 0.2, h: 310 } },
  { id: "pink", name: "ピンク", seed: { l: 0.567, c: 0.2, h: 355 } },
  { id: "orange", name: "オレンジ", seed: { l: 0.567, c: 0.17, h: 50 } },
  { id: "teal", name: "ティール", seed: { l: 0.567, c: 0.12, h: 195 } },
  { id: "graphite", name: "グラファイト", seed: { l: 0.5, c: 0, h: 260 } },
];

/** 背景の色合い。明るさは標準の色のまま、色相と鮮やかさを替える (モノトーンのダークは真っ黒) */
export const SURFACES: { id: string; name: string; h: number; c: [number, number] }[] = [
  { id: "standard", name: "標準", h: 261, c: [0.006, 0.008] },
  { id: "warm", name: "ウォーム", h: 75, c: [0.012, 0.012] },
  { id: "sage", name: "セージ", h: 150, c: [0.012, 0.014] },
  { id: "slate", name: "スレート", h: 250, c: [0.018, 0.026] },
  { id: "mono", name: "モノトーン", h: 0, c: [0, 0] },
];

/** 背景の色合いで変える変数と、鮮やかさの掛け率 (文字は控えめに) */
export const SURFACE_VARS: [string, number][] = [
  ["--bg", 1],
  ["--panel", 1],
  ["--sidebar", 1],
  ["--border", 1.2],
  ["--text", 0.6],
  ["--muted", 1],
  ["--row-alt", 1],
  ["--row-hover", 1],
];

/** モノトーンのダーク (有機 EL 向けに背景を黒に) */
const MONO_DARK_L: Record<string, number> = {
  "--bg": 0,
  "--sidebar": 0,
  "--panel": 0.18,
  "--border": 0.28,
  "--row-alt": 0.2,
  "--row-hover": 0.24,
};

export const ACCENT_VARS = ["--accent", "--accent-soft", "--accent-text", "--sel", "--sel-focus", "--ipod-screen"];

/** 保存した値 (見本の id か #rrggbb) から色の元を決める。分からなければ null (既定) */
export function accentSeed(pref: string | null): Oklch | null {
  if (!pref || pref === DEFAULT_ACCENT) return null;
  const preset = ACCENTS.find((a) => a.id === pref);
  if (preset) return preset.seed;
  const c = hexToOklch(pref);
  if (!c) return null;
  // ほとんど灰色なら色相に意味が無いので灰色にする
  return c.c < 0.02 ? { ...c, c: 0 } : c;
}

/** 背景の色合いの変数。base は標準の色 (今のライト / ダーク) */
export function surfaceVars(id: string, dark: boolean, base: Record<string, string>): Record<string, string> {
  const s = SURFACES.find((x) => x.id === id);
  if (!s || s.id === DEFAULT_SURFACE) return {};
  const out: Record<string, string> = {};
  for (const [name, weight] of SURFACE_VARS) {
    const b = hexToOklch(base[name] ?? "");
    if (!b) continue;
    const l = s.id === "mono" && dark ? (MONO_DARK_L[name] ?? b.l) : b.l;
    out[name] = oklchToHex({ l, c: s.c[dark ? 1 : 0] * weight, h: s.h });
  }
  return out;
}

const WHITE = "#ffffff";
const DARK_TEXT = "#1d1f23";
/** アクセントの文字と、地の色 (パネル) との差。既定の青と同じくらい */
const ACCENT_ON_PANEL = 4.6;
/** アクセントの地の上の白い文字がこれより読みにくければ、暗い文字にする (既定の青のダークは約 3.4) */
const WHITE_ON_ACCENT = 3;

/** アクセントカラーの変数。panel は今のパネルの色 (アクセントの文字が読める濃さを決める) */
export function accentVars(seed: Oklch, dark: boolean, panel: string): Record<string, string> {
  const at = (l: number, c = seed.c) => oklchToHex({ l, c, h: seed.h });
  // ライトは暗くしていき、ダークは明るくしていって、パネルの上で読める最初の明るさ
  let l = dark ? Math.max(seed.l, 0.6) : Math.min(seed.l, 0.62);
  for (let i = 0; i < 80 && contrast(at(l), panel) < ACCENT_ON_PANEL; i++) l += dark ? 0.005 : -0.005;
  const accent = at(l);
  const ratio = seed.c / 0.19;
  // 淡い地と選んだ行は、パネルからの明るさの差を既定の青と同じにする (黒い背景でも浮きすぎない)
  const p = hexToOklch(panel)?.l ?? (dark ? 0.261 : 1);
  return {
    "--accent": accent,
    "--accent-soft": dark ? at(p + 0.057, 0.052 * ratio) : at(p - 0.059, 0.025 * ratio),
    "--accent-text": contrast(WHITE, accent) >= WHITE_ON_ACCENT ? WHITE : DARK_TEXT,
    "--sel": dark ? at(p + 0.129, 0.065 * ratio) : at(p - 0.087, 0.036 * ratio),
    "--sel-focus": accent,
    "--ipod-screen": dark ? accent : at(l + 0.033),
  };
}
