// Photos in Ask Autoheal (issue #46): the router's lights, a cable, an error on screen. Each one is shrunk here, before
// it leaves the window: at most LONG_SIDE pixels on its long side, re-encoded as JPEG (which drops EXIF, GPS and every
// other tag the camera wrote), then its metadata segments cut again by `stripJpeg` in case a browser kept some. The
// service (crates/agent/src/photos.rs) and the proxy check the same limits.

/** Photos per message (photos.rs `MAX`). */
export const MAX_PHOTOS = 3;
/** The long side in pixels: Claude's own limit before it scales an image down (Haiku reads it as sent). */
export const LONG_SIDE = 1568;
/** A photo's data URL in characters, aimed at (the service takes 1 000 000: photos.rs `MAX_CHARS`). */
export const TARGET_CHARS = 700_000;
/** Each next try when a photo is still too big: smaller and more compressed. */
const TRIES = [
  { side: LONG_SIDE, quality: 0.8 },
  { side: LONG_SIDE, quality: 0.6 },
  { side: 1200, quality: 0.6 },
  { side: 900, quality: 0.5 },
];

/** Width and height that fit `max` on the long side, never larger than the photo was. */
export function fitSize(w: number, h: number, max = LONG_SIDE): { w: number; h: number } {
  const k = Math.min(1, max / Math.max(w, h));
  return { w: Math.max(1, Math.round(w * k)), h: Math.max(1, Math.round(h * k)) };
}

/** A JPEG without its metadata segments (APP1 to APP15: EXIF with GPS, XMP, ICC...; COM), up to the image data;
 *  anything else as it is. */
export function stripJpeg(b: Uint8Array): Uint8Array {
  if (b[0] !== 0xff || b[1] !== 0xd8) return b;
  const keep: Uint8Array[] = [b.subarray(0, 2)];
  let i = 2;
  while (i + 4 <= b.length && b[i] === 0xff) {
    const m = b[i + 1];
    if (m === 0xda) break; // start of scan: the rest is image data
    const end = i + 2 + ((b[i + 2] << 8) | b[i + 3]);
    if ((m < 0xe1 || m > 0xef) && m !== 0xfe) keep.push(b.subarray(i, end));
    i = end;
  }
  keep.push(b.subarray(i));
  const out = new Uint8Array(keep.reduce((n, p) => n + p.length, 0));
  let o = 0;
  for (const p of keep) {
    out.set(p, o);
    o += p.length;
  }
  return out;
}

/** A data URL the service takes (photos.rs `valid`). */
export const sendable = (url: string) => url.length <= TARGET_CHARS && /^data:image\/(jpeg|png|webp);base64,[A-Za-z0-9+/]+={0,2}$/.test(url);

function dataUrl(b: Uint8Array): string {
  let s = "";
  for (let i = 0; i < b.length; i += 0x8000) s += String.fromCharCode(...b.subarray(i, i + 0x8000));
  return "data:image/jpeg;base64," + btoa(s);
}

/** A picked, pasted or dropped image, ready to send: shrunk, JPEG, without metadata. Rejects what isn't an image the
 *  browser can read. The camera's orientation is applied first (createImageBitmap's default, "from-image"). */
export async function shrink(file: Blob): Promise<string> {
  if (!file.type.startsWith("image/")) throw new Error("not an image");
  const bmp = await createImageBitmap(file);
  try {
    let url = "";
    for (const t of TRIES) {
      const { w, h } = fitSize(bmp.width, bmp.height, t.side);
      const c = document.createElement("canvas");
      [c.width, c.height] = [w, h];
      const g = c.getContext("2d")!;
      g.fillStyle = "#fff"; // a transparent screenshot reads on white, not black
      g.fillRect(0, 0, w, h);
      g.drawImage(bmp, 0, 0, w, h);
      const blob = await new Promise<Blob | null>((ok) => c.toBlob(ok, "image/jpeg", t.quality));
      if (!blob) throw new Error("could not encode");
      url = dataUrl(stripJpeg(new Uint8Array(await blob.arrayBuffer())));
      if (sendable(url)) return url;
    }
    throw new Error("too large");
  } finally {
    bmp.close();
  }
}

/** The images among what was pasted or dropped. */
export const imagesOf = (items: Iterable<File>) => [...items].filter((f) => f.type.startsWith("image/"));
