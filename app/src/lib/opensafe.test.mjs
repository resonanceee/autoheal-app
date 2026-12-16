// pnpm test (node --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { joinPath, runsCode } from "./opensafe.ts";

test("a click opens videos and documents, but only shows programs, installers and disk images", () => {
  for (const f of ["IMG_4021.MOV", "Wedding raw.mp4", "Holiday 2024.zip", "Taxes.pdf", "clip.mkv"]) assert.equal(runsCode(f), false, f);
  for (const f of ["setup.EXE", "Autoheal.dmg", "Ubuntu 24.04.iso", "x.msi", "a.app", "run.command", "y.bat", "z.ps1", "p.pkg", "q.AppImage"])
    assert.equal(runsCode(f), true, f);
});

test("folder and name join with the folder's own separator", () => {
  assert.equal(joinPath("/Users/anna/Movies", "IMG_4021.MOV"), "/Users/anna/Movies/IMG_4021.MOV");
  assert.equal(joinPath("/Users/anna/Movies/", "a.mp4"), "/Users/anna/Movies/a.mp4");
  assert.equal(joinPath("C:\\Users\\Anna\\Videos", "a.mp4"), "C:\\Users\\Anna\\Videos\\a.mp4");
  assert.equal(joinPath("\\\\nas\\share", "a.mp4"), "\\\\nas\\share\\a.mp4");
});
