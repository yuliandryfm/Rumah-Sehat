/**
 * UUIDv7 (RFC 9562 §5.7) dibuat di peramban untuk ID idempotensi yang diminta API (mis. `corporate_participant_id`,
 * KU-05): 48 bit milidetik Unix, versi `7`, varian `10`, sisanya acak dari `crypto.getRandomValues` (Web Crypto, tersedia
 * di semua peramban modern dan Node 20+). Tanpa dependensi npm. Bukan rahasia dan bukan pengenal sesi.
 */
export function uuidv7(sekarang: number = Date.now(), acak: (b: Uint8Array) => void = isiAcak): string {
  const b = new Uint8Array(16);
  acak(b);
  // 48 bit waktu, big-endian. Pembagian (bukan geser bit) karena operator bit JavaScript hanya 32 bit.
  let t = Math.max(0, Math.trunc(sekarang));
  for (let i = 5; i >= 0; i -= 1) {
    b[i] = t % 256;
    t = Math.floor(t / 256);
  }
  b[6] = ((b[6] ?? 0) & 0x0f) | 0x70;
  b[8] = ((b[8] ?? 0) & 0x3f) | 0x80;
  const h = Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
}

function isiAcak(b: Uint8Array): void {
  crypto.getRandomValues(b);
}

/** Bentuk UUIDv7 (huruf kecil), untuk test dan pemeriksaan. */
export const POLA_UUIDV7 = /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
