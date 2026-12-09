export interface GalatVersiAset {
  /** Path relatif terhadap akar repo, pemisah "/". */
  berkas: string;
  baris: number;
  pesan: string;
  /** Offset karakter rujukan di berkas (untuk perbaikan otomatis). */
  awal?: number;
  /** Teks rujukan saat ini (path dan ?v= bila ada). */
  lama?: string;
  /** Teks pengganti; tidak ada bila galat tidak dapat diperbaiki otomatis (konflik, interpolasi terlarang). */
  baru?: string;
}
export const PANJANG_VERSI: number;
export const INTERPOLASI_DIIZINKAN: string[];
export const DIREKTORI_TEMA: string;
export function hashBerkas(path: string): string;
export function rantai(themesDir: string, tema: string): string[];
export function periksaVersiAset(themesDir: string, akar?: string): { galat: GalatVersiAset[] };
export function perbaruiVersiAset(themesDir: string, akar?: string): string[];
