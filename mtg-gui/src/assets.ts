// Art, fonts and placeholders.
//
// Every image is optional: a card with no art file renders as a coloured
// frame with its initials, so the page works from a bare checkout and in
// CI with no generated assets at all.

import type { Color } from "./protocol.js";

interface ManifestImage { name: string; kind: string; file: string }
interface Manifest { art_size?: [number, number]; images: Record<string, ManifestImage> }

type Loaded = HTMLImageElement & { ready?: boolean };

const images = new Map<string, Loaded | null>(); // path -> image, or null once it failed
let manifest: Manifest = { images: {} };
let byName = new Map<string, string>();          // card or token name -> path

export async function loadManifest(): Promise<void> {
  try {
    const r = await fetch("assets/art/manifest.json", { cache: "no-cache" });
    if (r.ok) {
      manifest = (await r.json()) as Manifest;
      byName = new Map();
      for (const img of Object.values(manifest.images || {})) {
        if (img.kind === "cards" || img.kind === "tokens") byName.set(img.name, `assets/art/${img.file}`);
      }
    }
  } catch {
    // No manifest: everything is a placeholder.
  }
}

export async function fontsReady(): Promise<void> {
  try {
    await Promise.all([document.fonts.load("8px Silkscreen"), document.fonts.load("8px PressStart")]);
  } catch { /* system font fallback */ }
}

function load(path: string): Loaded | null {
  if (images.has(path)) return images.get(path) ?? null;
  const img: Loaded = new Image();
  images.set(path, img);
  img.onload = () => { img.ready = true; };
  img.onerror = () => { images.set(path, null); };
  img.src = path;
  return img;
}

/**
 * The card names a stack item's display name could be art for, best first.
 *
 * The engine names a stack item for a person to read, not for a lookup.
 * There are three shapes and it is worth naming them, because undoing them
 * by guessing is what went wrong:
 *
 * - a spell is its card's name;
 * - an activated ability is `"<card> ability"` (`view.rs`);
 * - a trigger is `"<source>'s <phrase>"`, with an optional
 *   `" (<description>)"` (`triggers.rs`, `named`), and the log form adds
 *   `" (#12)"` after the source.
 *
 * The card name inside any of those may itself contain `'s ` — Ghoulcaller's
 * Bell, Geistcatcher's Rig, Ludevic's Test Subject — and the strip this
 * replaces took the FIRST one and everything after it. So every activated
 * ability missed outright ("Ghoulcaller's Bell ability" looked up
 * "Ghoulcaller"), and a trigger on a possessive card missed too, while
 * "Doomed Traveler's dies trigger" happened to work and hid it (issue
 * #528). A trigger's own possessive is the LAST `'s ` in the name, and the
 * `" ability"` suffix has to come off before any of it.
 */
export function artNames(name: string): string[] {
  const out: string[] = [];
  const push = (s: string) => { if (s && !out.includes(s)) out.push(s); };
  push(name);
  push(name.replace(/\s*\(#\d+\).*$/, ""));
  for (const n of [...out]) {
    if (n.endsWith(" ability")) push(n.slice(0, -" ability".length));
    const head = n.replace(/\s*\([^)]*\)\s*$/, "");
    const cut = head.lastIndexOf("'s ");
    if (cut > 0) push(head.slice(0, cut));
  }
  // A token its maker does not name is "Spirit Token" (CR 111.4), and its
  // art is filed under what it is.
  for (const n of [...out]) if (n.endsWith(" Token")) push(n.slice(0, -" Token".length));
  return out;
}

/**
 * The loaded art image for a card or token name, or null. An ability on
 * the stack is named for its source ("Doomed Traveler's trigger", "Geist
 * of Saint Traft (#12)"), and shows that card's art.
 */
export function artFor(name: string, isToken: boolean): HTMLImageElement | null {
  let path: string | undefined;
  for (const candidate of artNames(name)) {
    path = byName.get(candidate);
    if (path) break;
  }
  if (!path && isToken) path = `assets/art/tokens/${slug(name.replace(/ Token$/, ""))}.png`;
  if (!path) return null;
  const img = load(path);
  return img && img.ready ? img : null;
}

/**
 * The path of the art file for a card or token name, or null when the
 * manifest has none. For a page that puts the art in an `<img>` rather than
 * on the canvas (the draft page), which wants the path and not the loaded
 * image. A double-faced card is named "Front // Back" in a draft pool; its
 * art is filed under the front face.
 */
export function artPath(name: string): string | null {
  const front = name.split(" // ")[0];
  for (const candidate of artNames(front)) {
    const path = byName.get(candidate);
    if (path) return path;
  }
  return null;
}

/** A UI piece from assets/art/ui, or null. */
export function uiImage(name: string): HTMLImageElement | null {
  const img = load(`assets/art/ui/${name}.png`);
  return img && img.ready ? img : null;
}

export function slug(name: string): string {
  return name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
}

export type Rgb = [number, number, number];

// Colour identity → palette. Multicolour is gold; none is stone.
export const COLOR_RGB: Record<Color, Rgb> = {
  White: [232, 220, 180], Blue: [80, 120, 200], Black: [70, 50, 80],
  Red: [190, 70, 50], Green: [70, 130, 70],
};
export function frameColor(colors: Color[] | undefined): Rgb {
  if (!colors || colors.length === 0) return [120, 118, 125];
  if (colors.length > 1) return [190, 160, 70];
  return COLOR_RGB[colors[0]] || [120, 118, 125];
}
export function rgb([r, g, b]: Rgb, a = 1): string {
  return a === 1 ? `rgb(${r},${g},${b})` : `rgba(${r},${g},${b},${a})`;
}
export function darker([r, g, b]: Rgb, f = 0.55): string {
  return `rgb(${Math.round(r * f)},${Math.round(g * f)},${Math.round(b * f)})`;
}

/** Draw the art (or its placeholder) into a w×h window at x,y. */
export function drawArt(ctx: CanvasRenderingContext2D, x: number, y: number, w: number, h: number,
  name: string, colors: Color[] | undefined, isToken: boolean): void {
  const img = artFor(name, isToken);
  if (img) {
    ctx.drawImage(img, 0, 0, img.width, img.height, x, y, w, h);
    return;
  }
  const c = frameColor(colors);
  ctx.fillStyle = darker(c, 0.35);
  ctx.fillRect(x, y, w, h);
  ctx.fillStyle = rgb(c, 0.5);
  // A diagonal band so a placeholder is never mistaken for a blank.
  ctx.beginPath();
  ctx.moveTo(x, y + h); ctx.lineTo(x + w, y); ctx.lineTo(x + w, y + Math.max(4, h / 3)); ctx.lineTo(x + Math.max(4, w / 3), y + h);
  ctx.closePath(); ctx.fill();
  const initials = name.split(/[\s,]+/).filter(Boolean).slice(0, 3).map(s => s[0].toUpperCase()).join("");
  ctx.fillStyle = "#f0e8d8";
  ctx.font = (h >= 40 ? "16px" : "8px") + " PressStart";
  ctx.textBaseline = "middle"; ctx.textAlign = "center";
  ctx.fillText(initials, x + w / 2, y + h / 2 + 1);
  ctx.textAlign = "left"; ctx.textBaseline = "top";
}
