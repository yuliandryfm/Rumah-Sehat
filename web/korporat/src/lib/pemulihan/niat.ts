/**
 * Niat jawaban rekan yang tertunda karena login ulang (rancangan A32-T15 K-04, review keamanan S-07 dan C-3,
 * KEPUTUSAN-1083). Disimpan di `sessionStorage` (per origin dan per tab, SRC-1770), tidak pernah di URL. Niat hanya
 * membuka panel konfirmasi dengan pilihan terisi; HR tetap menekan tombol sekali lagi (tanpa POST otomatis).
 *
 * Aturan:
 * - Niat terikat ke hash subjek sesi saat disimpan (C-3). Sesudah kembali, hash subjek sesi baru harus sama; selain
 *   itu (termasuk login ulang tanpa sesi aktif yang tidak membawa `reauth_sub`) niat dibuang.
 * - Skema ketat: tepat empat kunci, `request_id` UUID, `response` `confirm`/`reject`, `kedaluwarsa` epoch ms bulat,
 *   `subjek` hash heksadesimal 64 karakter. Kunci lain atau nilai lain berarti niat dibuang (S-07).
 * - Berlaku 5 menit; kedaluwarsa di luar jendela itu (lewat, atau lebih jauh dari 5 menit ke depan) dibuang.
 * - Dibaca sekali: setiap pembacaan menghapus niat, sah atau tidak.
 * - Dihapus juga pada setiap 401 selain `2008` (S-07) dan saat keluar.
 */

export type JawabanRekan = "confirm" | "reject";

export interface Niat {
  readonly request_id: string;
  readonly response: JawabanRekan;
  readonly kedaluwarsa: number;
  readonly subjek: string;
}

/** Bagian `Storage` yang dipakai (memudahkan test dan penyimpanan tiruan). */
export interface PenyimpananNiat {
  getItem(kunci: string): string | null;
  setItem(kunci: string, nilai: string): void;
  removeItem(kunci: string): void;
}

export const KUNCI_NIAT = "rs-korporat:niat-pemulihan";
export const UMUR_NIAT_MS = 5 * 60 * 1000;

const POLA_UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const POLA_SUBJEK = /^[0-9a-f]{64}$/;
const KUNCI_SAH = ["kedaluwarsa", "request_id", "response", "subjek"];

/** `sessionStorage` peramban, atau `null` bila tidak ada atau diblokir (misalnya kebijakan peramban). */
export function penyimpananSesi(): PenyimpananNiat | null {
  try {
    return typeof window === "undefined" ? null : window.sessionStorage;
  } catch {
    return null;
  }
}

export function hapusNiat(p: PenyimpananNiat | null): void {
  try {
    p?.removeItem(KUNCI_NIAT);
  } catch {
    // Penyimpanan tidak dapat diakses: tidak ada niat yang dapat tersisa di sana.
  }
}

/** Menyimpan niat baru (berlaku 5 menit sejak `sekarang`). Gagal menyimpan = tanpa niat, HR mencari permintaannya lagi. */
export function simpanNiat(
  p: PenyimpananNiat | null,
  isi: { readonly request_id: string; readonly response: JawabanRekan; readonly subjek: string },
  sekarang: number,
): void {
  const niat: Niat = { request_id: isi.request_id, response: isi.response, kedaluwarsa: sekarang + UMUR_NIAT_MS, subjek: isi.subjek };
  try {
    p?.setItem(KUNCI_NIAT, JSON.stringify(niat));
  } catch {
    // Kuota penuh atau diblokir: lanjut tanpa niat.
  }
}

function sah(nilai: unknown, subjek: string, sekarang: number): Niat | null {
  if (typeof nilai !== "object" || nilai === null || Array.isArray(nilai)) return null;
  const o = nilai as Record<string, unknown>;
  const kunci = Object.keys(o).sort();
  if (kunci.length !== KUNCI_SAH.length || kunci.some((k, i) => k !== KUNCI_SAH[i])) return null;
  const { request_id, response, kedaluwarsa } = o;
  if (typeof request_id !== "string" || !POLA_UUID.test(request_id)) return null;
  if (response !== "confirm" && response !== "reject") return null;
  if (typeof kedaluwarsa !== "number" || !Number.isSafeInteger(kedaluwarsa)) return null;
  if (kedaluwarsa <= sekarang || kedaluwarsa > sekarang + UMUR_NIAT_MS) return null;
  if (typeof o["subjek"] !== "string" || !POLA_SUBJEK.test(o["subjek"])) return null;
  if (!POLA_SUBJEK.test(subjek) || o["subjek"] !== subjek) return null;
  return { request_id, response, kedaluwarsa, subjek };
}

/**
 * Membaca lalu menghapus niat. `null` bila tidak ada, rusak, kedaluwarsa, atau milik subjek lain (`subjek` = hash
 * subjek sesi saat ini dari server).
 */
export function ambilNiat(p: PenyimpananNiat | null, subjek: string, sekarang: number): Niat | null {
  let mentah: string | null;
  try {
    mentah = p?.getItem(KUNCI_NIAT) ?? null;
  } catch {
    return null;
  }
  if (mentah === null) return null;
  hapusNiat(p);
  let nilai: unknown;
  try {
    nilai = JSON.parse(mentah);
  } catch {
    return null;
  }
  return sah(nilai, subjek, sekarang);
}
