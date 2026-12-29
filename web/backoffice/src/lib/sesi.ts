import { RC } from "@rs/api-client";

/**
 * Teks galat sesi berakhir (401 / `RC.belumLogin`) yang sama untuk semua klien Back Office (TD-2814). Kalimat "Masuk
 * lagi" ditemani tautan di `komponen/PesanGalat.tsx`, jadi teks ini tidak berdiri sendiri di layar.
 */
export const PESAN_SESI_BERAKHIR = "Sesi Anda berakhir. Masuk lagi untuk melanjutkan.";

/** Galat yang ditampilkan dengan `PesanGalat`: bentuk minimum `Gagal` semua klien Back Office. */
export interface GalatTampil {
  readonly status: number;
  readonly kode?: string | null;
  readonly pesan: string;
}

/** Halaman bawaan bila jalur tidak bisa dibaca dari browser (render server). */
const JALUR_BAWAAN = "/";

/**
 * Galat yang perlu tautan "Masuk lagi": status 401, atau kode `RC.belumLogin` (2001) walau status tidak sampai (mis.
 * galat dibentuk ulang klien). Kode lain dengan status selain 401 tidak.
 */
export function perluMasukLagi(galat: { readonly status: number; readonly kode?: string | null }): boolean {
  return galat.status === 401 || galat.kode === RC.belumLogin;
}

/**
 * Tautan masuk lagi ke alur login BFF; `return_to` (didukung `/auth/login`, divalidasi `safeReturnPath`) hanya jalur,
 * tanpa query, supaya staf kembali ke layar yang sama.
 */
export function tautanMasukLagi(): string {
  const jalur = typeof window === "undefined" ? JALUR_BAWAAN : window.location.pathname;
  return `/auth/login?return_to=${encodeURIComponent(jalur)}`;
}
