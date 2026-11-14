#!/usr/bin/env node
// Compares two Music backup sets (from the app or from `real_music_backup`)
// and says what changed, inside the sandbox folder and outside it.
// Read-only: it opens the two sets' files and prints.
//
//   node scripts/music-backup-diff.mjs <before set> <after set> [sandbox folder name]
//
// Each set is a backup folder holding `manifest.json` and `playlists.json`.
// Both must be whole, verified ("matched") sets of the same library, the
// before set older than the after set.
//
// A playlist or folder counts as the sandbox's only when it is under the
// folder "rbxport sandbox" (or the name given) in every set it is in. A real
// playlist moved into the sandbox, or out of it, is a change outside it.
// Only the entries of a smart playlist present in both sets are left to
// Music; a smart playlist that came, went, was renamed or moved is outside.
//
// Exit codes: 0 when nothing outside the sandbox changed and no track
// dropped out of every playlist; 1 when something did; 2 when the sets
// can't be compared.

import { existsSync, readFileSync, statSync } from "node:fs";
import { basename, join } from "node:path";

function refuse(why) {
  console.error(`Not compared: ${why}`);
  process.exit(2);
}

const args = process.argv.slice(2);
if (args.length < 2 || args.length > 3) {
  refuse(
    "give exactly a before set, an after set and, optionally, the sandbox folder name.\n" +
      "usage: node scripts/music-backup-diff.mjs <before set> <after set> [sandbox folder name]",
  );
}
const [beforeArg, afterArg, sandboxName = "rbxport sandbox"] = args;

function load(dir) {
  if (!existsSync(dir) || !statSync(dir).isDirectory()) refuse(`${dir} is not a backup folder.`);
  if (basename(dir).endsWith(".partial")) refuse(`${dir} is a backup that didn't finish.`);
  for (const file of ["manifest.json", "playlists.json"]) {
    if (!existsSync(join(dir, file))) refuse(`${dir} has no ${file}.`);
  }
  try {
    const manifest = JSON.parse(readFileSync(join(dir, "manifest.json"), "utf8"));
    const data = JSON.parse(readFileSync(join(dir, "playlists.json"), "utf8"));
    const verified = manifest.verified?.outcome;
    if (verified !== "matched") refuse(`${dir} was not verified (${verified ?? "no outcome"}).`);
    return {
      dir,
      at: data.exportedAt,
      time: Date.parse(manifest.createdAt.replace(" +00:00", "Z").replace(" ", "T")),
      library: data.libraryId,
      playlists: new Map(data.playlists.map((p) => [p.persistentId, p])),
      tracks: data.tracks,
    };
  } catch (error) {
    refuse(`${dir} could not be read: ${error.message}`);
  }
}

const before = load(beforeArg);
const after = load(afterArg);
if (before.library !== after.library) refuse(`the sets are of different libraries (${before.library}, ${after.library}).`);
if (!(before.time < after.time)) refuse("the before set is not older than the after set.");

// Ids under the sandbox folder in one set, the folder itself included.
function sandboxOf(set) {
  const inside = new Set();
  for (const p of set.playlists.values()) {
    if (p.kind === "folder" && p.parentId === null && p.name.toLowerCase() === sandboxName.toLowerCase()) {
      inside.add(p.persistentId);
    }
  }
  for (let grew = true; grew; ) {
    grew = false;
    for (const p of set.playlists.values()) {
      if (p.parentId && inside.has(p.parentId) && !inside.has(p.persistentId)) {
        inside.add(p.persistentId);
        grew = true;
      }
    }
  }
  return inside;
}
const sandboxBefore = sandboxOf(before);
const sandboxAfter = sandboxOf(after);
const inSandbox = (id) =>
  (!before.playlists.has(id) || sandboxBefore.has(id)) && (!after.playlists.has(id) || sandboxAfter.has(id));

const title = (set, id) => {
  const t = set.tracks[id];
  return t ? `${t.artist} – ${t.title}` : id;
};
const nameOf = (set, id) => (id ? set.playlists.get(id)?.name ?? id : "(top level)");
const items = (p) => (Array.isArray(p.items) ? p.items : []);

// Tracks added and removed, counting copies.
function entryChanges(was, now) {
  const count = new Map();
  for (const id of items(was)) count.set(id, (count.get(id) ?? 0) + 1);
  for (const id of items(now)) count.set(id, (count.get(id) ?? 0) - 1);
  const added = [];
  const removed = [];
  for (const [id, n] of count) {
    for (let i = 0; i < Math.abs(n); i++) (n > 0 ? removed : added).push(id);
  }
  const reordered = added.length === 0 && removed.length === 0 && items(was).join() !== items(now).join();
  return { added, removed, reordered };
}

const groups = { sandbox: [], outside: [], smart: [] };
const ids = new Set([...before.playlists.keys(), ...after.playlists.keys()]);
for (const id of ids) {
  const was = before.playlists.get(id);
  const now = after.playlists.get(id);
  const p = now ?? was;
  const place = [];
  if (!was) place.push(`new ${p.kind} in ${nameOf(after, p.parentId)}`);
  else if (!now) place.push(`gone (was a ${p.kind} in ${nameOf(before, p.parentId)}, ${items(was).length} entries)`);
  else {
    if (was.name !== now.name) place.push(`renamed from "${was.name}"`);
    if (was.parentId !== now.parentId) place.push(`moved from ${nameOf(before, was.parentId)} to ${nameOf(after, now.parentId)}`);
    if (was.kind !== now.kind) place.push(`kind ${was.kind} → ${now.kind}`);
  }
  const entries = [];
  if (was && now) {
    const { added, removed, reordered } = entryChanges(was, now);
    if (added.length || removed.length) {
      entries.push(`entries ${items(was).length} → ${items(now).length}`);
      for (const t of added) entries.push(`  + ${title(after, t)}`);
      for (const t of removed) entries.push(`  - ${title(before, t)}`);
    } else if (reordered) entries.push("entries reordered");
  }
  if (place.length === 0 && entries.length === 0) continue;
  const head = `${p.kind} "${p.name}" (${id})`;
  if (inSandbox(id)) groups.sandbox.push([head, ...place, ...entries]);
  else if (p.kind === "smart" && place.length === 0) groups.smart.push([head, ...entries]);
  else groups.outside.push([head, ...place, ...entries]);
}

// A track that was in a playlist (not a smart one) before and is in no
// playlist afterwards: possibly gone from the library. Only the app's
// runtime check sees the whole library.
const listedBefore = new Set(
  [...before.playlists.values()].filter((p) => p.kind !== "smart").flatMap(items),
);
const stillListed = new Set([...after.playlists.values()].flatMap(items));
const unlisted = [...listedBefore].filter((id) => !stillListed.has(id));

console.log(`before: ${before.at}  (${before.dir})\nafter:  ${after.at}  (${after.dir})\nboth verified, library ${before.library}\n`);
const show = (heading, list) => {
  console.log(`${heading}: ${list.length === 0 ? "no changes" : `${list.length} changed`}`);
  for (const [head, ...rest] of list) console.log(`  ${head}\n${rest.map((l) => `    ${l}`).join("\n")}`);
  console.log();
};
show(`Inside "${sandboxName}"`, groups.sandbox);
show("Outside the sandbox", groups.outside);
show("Smart playlists' entries (Music changes these itself)", groups.smart);
console.log(`Tracks in no playlist any more: ${unlisted.length === 0 ? "none" : unlisted.length}`);
for (const id of unlisted) console.log(`  ${title(before, id)} (${id})`);

process.exit(groups.outside.length > 0 || unlisted.length > 0 ? 1 : 0);
