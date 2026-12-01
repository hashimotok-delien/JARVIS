/**
 * Name to show when addressing the user.
 *
 * 「様」 is appended unless the name already carries an honorific or is a title
 * that stands on its own ("ボス"). Mirrors `Settings::display_name` in
 * `src-tauri/src/models.rs` so the UI greeting and the AI agree.
 */
const TITLES = [
  "ボス",
  "マスター",
  "チーフ",
  "シェフ",
  "ダンナ",
  "旦那",
  "オーナー",
];

const HONORIFICS = [
  "様",
  "さん",
  "ちゃん",
  "君",
  "氏",
  "殿",
  "先生",
  "先輩",
  "教授",
  "博士",
  "社長",
  "部長",
  "課長",
  "係長",
  "主任",
  "店長",
  "会長",
  "総裁",
  "陛下",
  "殿下",
  "閣下",
];

export function displayName(name: string | null | undefined): string {
  const trimmed = (name ?? "").trim();
  if (!trimmed) return "ボス";
  if (TITLES.includes(trimmed)) return trimmed;
  if (HONORIFICS.some((honorific) => trimmed.endsWith(honorific))) {
    return trimmed;
  }
  return `${trimmed}様`;
}
