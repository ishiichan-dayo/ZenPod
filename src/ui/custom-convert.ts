// カスタムの変換先 (配布リポジトリの Issue #38): 名前・形式・ffmpeg の符号化のオプションを設定で作り、
// 組み込みの変換先と同じ一覧から選べるようにする。オプションは Rust が使ってよいものだけを受け付ける (check_custom_convert)

import { t as tr } from "../i18n";
import { getStored, setStored } from "../infra/prefs";
import { invoke } from "../infra/tauri";
import { esc } from "./dom";
import { modal } from "./modal";

export type CustomFormat = "aac" | "alac" | "mp3";

export type CustomConvert = {
  id: string;
  name: string;
  format: CustomFormat;
  /** ffmpeg の符号化のオプション (空白で区切る) */
  args: string;
  /** これより高いビットレートの MP3・AAC の曲だけ変換する目安 (0 なら変換しない) */
  kbps: number;
};

const FORMATS: [CustomFormat, string][] = [
  ["aac", "AAC (.m4a)"],
  ["alac", "ALAC (.m4a)"],
  ["mp3", "MP3 (.mp3)"],
];

/** 変換先の値 ("custom:<id>") */
export const customValue = (c: CustomConvert) => `custom:${c.id}`;

export function customConverts(): CustomConvert[] {
  try {
    const v = JSON.parse(getStored("customConverts") ?? "[]");
    return Array.isArray(v) ? v.filter((c) => c && typeof c.id === "string") : [];
  } catch {
    return [];
  }
}

function saveCustomConverts(list: CustomConvert[]) {
  setStored("customConverts", JSON.stringify(list));
}

/** 変換先の一覧の末尾に足す、カスタムの変換先の選択肢 */
export function customOptionsHtml(current: string): string {
  const list = customConverts();
  if (!list.length) return "";
  return `<optgroup label="${esc(tr("カスタム"))}">${list
    .map((c) => `<option value="${esc(customValue(c))}" ${customValue(c) === current ? "selected" : ""}>${esc(c.name)}</option>`)
    .join("")}</optgroup>`;
}

export function isCustomValue(v: string): boolean {
  return customConverts().some((c) => customValue(c) === v);
}

/** 設定の一覧の行 */
export function customListHtml(): string {
  const label = (f: CustomFormat) => FORMATS.find(([k]) => k === f)?.[1] ?? f;
  return customConverts()
    .map(
      (c) => `<div class="field-row set-item cc-row">
        <div class="cc-text"><div class="cc-name">${esc(c.name)}</div><div class="cc-args">${esc(label(c.format))}${c.args ? ` · ${esc(c.args)}` : ""}</div></div>
        <button class="btn" data-cc-edit="${esc(c.id)}">${esc(tr("編集"))}</button>
        <button class="btn danger" data-cc-del="${esc(c.id)}">${esc(tr("削除"))}</button>
      </div>`,
    )
    .join("");
}

/** 消した変換先を選んでいた設定は既定に戻す */
function forget(id: string) {
  const v = `custom:${id}`;
  const defaults: [string, string][] = [
    ["convertLossless", "alac"],
    ["convertLossy", "aac:256"],
    ["convertAlways", "off"],
    ["convertAllTo", "aac:256"],
  ];
  for (const [key, def] of defaults) if (getStored(key) === v) setStored(key, def);
}

export function deleteCustomConvert(id: string) {
  saveCustomConverts(customConverts().filter((c) => c.id !== id));
  forget(id);
}

/** 追加・編集のダイアログ。保存したら true */
export async function editCustomConvert(id?: string): Promise<boolean> {
  const list = customConverts();
  const old = list.find((c) => c.id === id);
  let saved = false;
  await modal(
    `<h3>${esc(old ? tr("カスタムの変換先を編集") : tr("カスタムの変換先を追加"))}</h3>
     <div class="set-convert cc-form">
       <label for="cc-name">${esc(tr("名前"))}</label>
       <input type="text" id="cc-name" value="${esc(old?.name ?? "")}" placeholder="MP3 V0">
       <label for="cc-format">${esc(tr("形式"))}</label>
       <select id="cc-format">${FORMATS.map(([k, l]) => `<option value="${k}" ${k === (old?.format ?? "mp3") ? "selected" : ""}>${esc(l)}</option>`).join("")}</select>
       <label for="cc-args">${esc(tr("ffmpeg のオプション"))}</label>
       <input type="text" id="cc-args" class="cc-args-input" spellcheck="false" value="${esc(old?.args ?? "")}" placeholder="-c:a libmp3lame -q:a 0">
       <label for="cc-kbps" class="cc-kbps">${esc(tr("目安のビットレート"))}</label>
       <div class="cc-kbps cc-kbps-field"><input type="text" id="cc-kbps" inputmode="numeric" value="${old?.kbps ? old.kbps : ""}" placeholder="256"><span>kbps</span></div>
     </div>
     <div class="hint"><span class="cc-kbps">${esc(tr("MP3・AAC の曲は、目安のビットレートより高いものだけ変換します。"))}</span>${esc(tr("iPod で再生できない結果になることがあります。"))}</div>
     <div class="cc-error hidden" role="alert"></div>
     <div class="modal-actions"><button class="btn" data-x="cancel">${esc(tr("キャンセル"))}</button><button class="btn primary" data-x="ok">${esc(tr("保存"))}</button></div>`,
    (root, close) => {
      const $ = <T extends HTMLElement>(s: string) => root.querySelector<T>(s)!;
      const format = $<HTMLSelectElement>("#cc-format");
      const errEl = $<HTMLElement>(".cc-error");
      // ALAC は劣化なしなので、ビットレートの目安は要らない (非可逆の曲は変換しない)
      const syncKbps = () => root.querySelectorAll(".cc-kbps").forEach((e) => e.classList.toggle("hidden", format.value === "alac"));
      format.addEventListener("change", syncKbps);
      syncKbps();
      $("[data-x='cancel']").addEventListener("click", close);
      $("[data-x='ok']").addEventListener("click", async () => {
        const args = $<HTMLInputElement>("#cc-args").value.trim().split(/\s+/).filter(Boolean).join(" ");
        const fmt = format.value as CustomFormat;
        try {
          await invoke("check_custom_convert", { format: fmt, args });
        } catch (e) {
          errEl.textContent = String(e);
          errEl.classList.remove("hidden");
          return;
        }
        const kbps = fmt === "alac" ? 0 : Math.min(10000, Math.max(0, parseInt($<HTMLInputElement>("#cc-kbps").value, 10) || 0));
        const name = $<HTMLInputElement>("#cc-name").value.trim() || args || (FORMATS.find(([k]) => k === fmt)?.[1] ?? fmt);
        const item: CustomConvert = { id: old?.id ?? Date.now().toString(36), name, format: fmt, args, kbps };
        saveCustomConverts(old ? list.map((c) => (c.id === old.id ? item : c)) : [...list, item]);
        saved = true;
        close();
      });
      $<HTMLInputElement>("#cc-name").focus();
    },
    "cc-modal",
  );
  return saved;
}
