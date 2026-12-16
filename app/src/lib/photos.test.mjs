import { test } from "node:test";
import assert from "node:assert/strict";
import { fitSize, imagesOf, LONG_SIDE, MAX_PHOTOS, sendable, stripJpeg, TARGET_CHARS } from "./photos.ts";

test("photos shrink to the long side, never up, keeping their shape", () => {
  assert.deepEqual(fitSize(4032, 3024), { w: LONG_SIDE, h: 1176 });
  assert.deepEqual(fitSize(3024, 4032), { w: 1176, h: LONG_SIDE });
  assert.deepEqual(fitSize(800, 600), { w: 800, h: 600 }, "a small screenshot stays as it is");
  assert.deepEqual(fitSize(10000, 10), { w: LONG_SIDE, h: 2 });
  assert.deepEqual(fitSize(1, 99999), { w: 1, h: LONG_SIDE }, "never zero pixels");
});

test("EXIF, GPS and comments are cut from a JPEG, the picture stays", () => {
  // SOI, APP0 JFIF, APP1 "Exif" with a GPS tag, APP2 ICC, COM, DQT, SOS, image data, EOI.
  const jpeg = Uint8Array.from([0xff, 0xd8, 0xff, 0xe0, 0, 4, 0x4a, 0x46, 0xff, 0xe1, 0, 8, 0x45, 0x78, 0x69, 0x66, 0x47, 0x50, 0xff, 0xe2, 0, 3, 9,
    0xff, 0xfe, 0, 3, 0x21, 0xff, 0xdb, 0, 3, 7, 0xff, 0xda, 0, 2, 0xff, 0xe1, 3, 0xff, 0xd9]);
  const out = stripJpeg(jpeg);
  assert.deepEqual([...out], [0xff, 0xd8, 0xff, 0xe0, 0, 4, 0x4a, 0x46, 0xff, 0xdb, 0, 3, 7, 0xff, 0xda, 0, 2, 0xff, 0xe1, 3, 0xff, 0xd9], "image data after SOS is never touched");
  assert.ok(!Buffer.from(out).includes(Buffer.from("Exif")));
  const png = Uint8Array.from([0x89, 0x50, 0x4e, 0x47]);
  assert.equal(stripJpeg(png), png, "not a JPEG: as it is");
});

test("only small image data URLs are sent", () => {
  assert.ok(sendable("data:image/jpeg;base64,/9j/4AAQ"));
  assert.ok(!sendable("data:image/jpeg;base64," + "A".repeat(TARGET_CHARS)), "over the size aimed at");
  assert.ok(!sendable("https://example.com/router.jpg"));
  assert.ok(!sendable("data:image/svg+xml;base64,PHN2Zz4="));
  assert.equal(MAX_PHOTOS, 3);
  const f = (type) => ({ type });
  assert.deepEqual(imagesOf([f("image/png"), f("text/plain"), f("image/heic")]).map((x) => x.type), ["image/png", "image/heic"]);
});
