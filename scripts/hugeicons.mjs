#!/usr/bin/env node
// Writes the Hugeicons the Electron app imports as SVGs for the native app, which draws them as
// alpha masks tinted by the text color. Electron draws them with HugeiconsIcon's defaults: the
// icon's own 24x24 viewBox and 1.5 stroke. Run from anywhere: node scripts/hugeicons.mjs
import { readdirSync, readFileSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dirname, "..");
const src = join(root, "apps/desktop/src");
const out = join(root, "apps/native/app/assets/icons/hugeicons");
const icons = await import(join(root, "apps/desktop/node_modules/@hugeicons/core-free-icons/dist/esm/index.js"));

// The native app's archived games, which Electron has no screen for.
const nativeOnly = ["ArchiveIcon"];
// Drawn with `fill-current` in Electron: the outline filled in, as well as stroked.
const filled = ["PlayIcon", "StopIcon", "StarIcon"];

const used = new Set(nativeOnly);
for (const file of readdirSync(src, { recursive: true })) {
  if (!/\.tsx?$/.test(file)) continue;
  const text = readFileSync(join(src, file), "utf8");
  for (const [, names] of text.matchAll(/import\s*\{([^}]*)\}\s*from\s*["']@hugeicons\/core-free-icons["']/g)) {
    for (const name of names.split(",")) if (name.trim()) used.add(name.trim());
  }
}

const kebab = (name) => name.replace(/([a-z])([A-Z0-9])/g, "$1-$2").toLowerCase();
const svg = (paths, fill) =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="${fill ? "currentColor" : "none"}">` +
  paths
    .map(([tag, attrs]) => {
      const pairs = Object.entries(attrs).filter(([key]) => key !== "key");
      return `<${tag}${pairs.map(([key, value]) => ` ${kebab(key)}="${value}"`).join("")}/>`;
    })
    .join("") +
  "</svg>\n";

rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });
for (const name of [...used].sort()) {
  const paths = icons[name];
  if (!paths) throw new Error(`${name} is not in @hugeicons/core-free-icons`);
  const file = kebab(name.replace(/Icon$/, ""));
  writeFileSync(join(out, `${file}.svg`), svg(paths, false));
  if (filled.includes(name)) writeFileSync(join(out, `${file}-filled.svg`), svg(paths, true));
}
console.log(`${used.size} icons (${filled.length} also filled) in ${out}`);
