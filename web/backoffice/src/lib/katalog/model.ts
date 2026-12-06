import type { BackofficeComponents } from "@rs/api-client";

type S = BackofficeComponents["schemas"];

export type JenisLayanan = S["ServiceTypeDto"];
export type RekananPilihan = S["PartnerDto"];
export type LayananRekanan = S["PartnerServiceDto"];
export type JenisPaket = NonNullable<JenisLayanan["package_kind"]>;

/** Jenis paket korporat (DD A20 `package_kind`); kosong = bukan paket korporat. */
export const LABEL_JENIS_PAKET: Readonly<Record<JenisPaket, string>> = {
  mass_vaccination: "Vaksinasi massal",
  mass_mcu: "MCU massal",
  mass_lab: "Lab massal",
};

export const URUTAN_JENIS_PAKET: readonly JenisPaket[] = ["mass_vaccination", "mass_mcu", "mass_lab"];

export const LABEL_BUKAN_PAKET = "Bukan paket korporat";

export function labelJenisPaket(k: JenisPaket | null | undefined): string {
  return k === null || k === undefined ? LABEL_BUKAN_PAKET : LABEL_JENIS_PAKET[k];
}

export type PerlakuanPpn = NonNullable<JenisLayanan["tax_treatment"]>;

/** Tanda PPN per jenis layanan, diatur Keuangan (KEPUTUSAN-674); kosong = belum ditandai, belum dapat dipesan (KEPUTUSAN-1140). */
export const LABEL_PERLAKUAN_PPN: Readonly<Record<PerlakuanPpn, string>> = {
  taxable: "Kena PPN",
  exempt: "Bebas PPN",
};

export const LABEL_PPN_BELUM = "Belum ditandai Keuangan";

export function labelPerlakuanPpn(t: PerlakuanPpn | null | undefined): string {
  return t === null || t === undefined ? LABEL_PPN_BELUM : LABEL_PERLAKUAN_PPN[t];
}

/** Batas harga rekanan (Rupiah), sama dengan CHECK di database dan validasi server. */
export const HARGA_MAKS = 999_999_999_999;
/** Batas atas peserta per paket, sama dengan CHECK di database dan validasi server (KEPUTUSAN-576). */
export const PESERTA_MAKS = 100_000;
export const KODE_MAKS = 64;
export const NAMA_MAKS = 200;
export const DESKRIPSI_MAKS = 2000;
export const ALASAN_MAKS = 500;

/** Rupiah tanpa desimal dengan pemisah ribuan titik, misalnya `Rp110.000` (tanpa bergantung ICU peramban). */
export function formatRupiah(n: number): string {
  const negatif = n < 0;
  const digit = String(Math.abs(Math.trunc(n))).replace(/\B(?=(\d{3})+(?!\d))/g, ".");
  return `${negatif ? "-" : ""}Rp${digit}`;
}

/**
 * Mengurai isian harga: bilangan bulat Rupiah, boleh memakai titik pemisah ribuan atau spasi (`250.000`).
 * Desimal, huruf, tanda minus, dan nilai di atas batas ditolak (`null`); server memeriksa ulang.
 */
export function uraiHarga(teks: string): number | null {
  const bersih = teks.trim().replace(/[.\s]/g, "");
  if (!/^\d{1,12}$/.test(bersih)) return null;
  const n = Number(bersih);
  return n <= HARGA_MAKS ? n : null;
}

/** Kode jenis layanan: huruf kecil, angka, garis bawah; diawali huruf; paling banyak 4 angka (sama dengan server). */
export function kodeTampakValid(kode: string): boolean {
  return /^[a-z][a-z0-9_]{0,63}$/.test(kode) && (kode.match(/\d/g)?.length ?? 0) <= 4;
}

/** Mengurai isian jumlah peserta: bilangan bulat 1..100.000 (titik ribuan dan spasi boleh); selebihnya `null`. */
export function uraiPeserta(teks: string): number | null {
  const bersih = teks.trim().replace(/[.\s]/g, "");
  if (!/^\d{1,6}$/.test(bersih)) return null;
  const n = Number(bersih);
  return n >= 1 && n <= PESERTA_MAKS ? n : null;
}

/** Teks kapasitas paket, misalnya `10–50 orang`; kosong bila belum ada harga berlaku. */
export function teksKapasitas(min: number | null | undefined, max: number | null | undefined): string {
  return min === null || min === undefined || max === null || max === undefined ? "-" : `${String(min)}–${String(max)} orang`;
}
