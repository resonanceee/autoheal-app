// pnpm test (node --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { chatStories, pickStory } from "./demo-chat.ts";

const words = (s) => s.split(/\s+/).length;

test("website demo: each question in the pool, typed in other words, still finds its own conversation", () => {
  for (const os of ["windows", "macos", "linux"])
    for (const lang of ["en", "it", "de", "ru"])
      for (const mode of ["", "a", "b"]) {
        const all = chatStories(os, lang, mode, (n) => `Copied ${n}`);
        assert.equal(all.length, mode === "" ? 4 : os === "macos" ? 6 : 7);
        for (const s of all) {
          assert.equal(pickStory(all, s.ask), s);
          assert.equal(pickStory(all.filter((x) => x.ask !== s.ask).concat(s), ` ${s.ask.toUpperCase()}!`), s, `${os} ${lang}: ${s.ask}`);
          assert.ok(!/[–—]/.test(JSON.stringify(s)), "no dashes in copy");
          assert.equal(!!s.ui, mode === "b" && s.category === "bluetooth");
          // Only the Mac's real agent operates Settings: elsewhere no line may say it changes the setting "for you".
          if (os !== "macos") assert.ok(!s.fixSteps.some((x) => /for you|per te|für Sie|за вас/.test(x)), `${os} ${lang}: ${s.fixSteps}`);
        }
      }
});

test("website demo: the plain demo's examples are short chips, the internet first", () => {
  for (const lang of ["en", "it", "de", "ru"]) {
    const all = chatStories("windows", lang, "", (n) => n);
    assert.equal(all[0].category, "internet");
    for (const s of all) assert.ok(words(s.ask) <= 4, `${lang}: ${s.ask}`);
  }
});

test("website demo: a visitor's own words find the right example, anything else none", () => {
  const all = chatStories("windows", "en", "", (n) => n);
  const cat = (q) => pickStory(all, q)?.category;
  assert.equal(cat("the wifi is not working"), "internet");
  assert.equal(cat("can't get online"), "internet");
  assert.equal(cat("my microphone does not work in Zoom"), "audio");
  assert.equal(cat("I lost a file"), "recover");
  assert.equal(cat("my wifi printer is offline"), "printer");
  assert.equal(cat("my screen is blurry"), undefined);
  const de = chatStories("macos", "de", "", (n) => n);
  assert.equal(pickStory(de, "Das WLAN geht nicht")?.category, "internet");
  assert.equal(pickStory(de, "Mein Mikrofon ist stumm")?.category, "audio");
  assert.equal(pickStory(de, "Wie spät ist es?"), undefined);
  const it = chatStories("linux", "it", "", (n) => n);
  assert.equal(pickStory(it, "ho perso un file")?.category, "recover");
  const ru = chatStories("windows", "ru", "", (n) => n);
  assert.equal(pickStory(ru, "не работает интернет")?.category, "internet");
});
