import type { BadgeTone } from "@rs/ui";

export { formatRupiah, labelJenisPesanan, labelMetode, labelStatusPesanan, simulasi } from "../refund-pasien/model.ts";

/** Saringan antrean tindak lanjut refund: `semua` = Gagal dan Perlu dicek (bawaan API). */
export type SaringanRefund = "semua" | "failed" | "needs_review";

export const SARINGAN_REFUND: readonly { readonly kunci: SaringanRefund; readonly label: string }[] = [
  { kunci: "semua", label: "Semua" },
  { kunci: "failed", label: "Gagal" },
  { kunci: "needs_review", label: "Perlu dicek" },
];

/** Saringan kewajiban rekanan (bawaan API `open`). */
export type SaringanKewajiban = "open" | "settled";

export const SARINGAN_KEWAJIBAN: readonly { readonly kunci: SaringanKewajiban; readonly label: string }[] = [
  { kunci: "open", label: "Terbuka" },
  { kunci: "settled", label: "Selesai" },
];

export interface Label {
  readonly label: string;
  readonly tone: BadgeTone;
}

/** Status refund (PRD §3.6; AB-32 Gagal, AB-35 Perlu dicek). Kode asing tampil apa adanya (tidak ditebak). */
const STATUS_REFUND: Readonly<Record<string, Label>> = {
  processing: { label: "Diproses", tone: "info" },
  succeeded: { label: "Berhasil", tone: "success" },
  failed: { label: "Gagal", tone: "danger" },
  needs_review: { label: "Perlu dicek", tone: "warning" },
};

export const labelStatusRefund = (s: string): Label => STATUS_REFUND[s] ?? { label: s, tone: "neutral" };

/** Status kewajiban rekanan (AB-35: Keuangan menandai "Selesai" dengan rujukan bukti). */
const STATUS_KEWAJIBAN: Readonly<Record<string, Label>> = {
  open: { label: "Terbuka", tone: "warning" },
  settled: { label: "Selesai", tone: "success" },
};

export const labelStatusKewajiban = (s: string): Label => STATUS_KEWAJIBAN[s] ?? { label: s, tone: "neutral" };

/**
 * Kejadian refund (PRD §3.5, tabel RF-01..RF-18; kode yang diterima DB: CHECK `ck_refund_refund_case`). Label pendek
 * diringkas dari kolom kejadian PRD; kode asing tampil apa adanya.
 */
const KASUS: Readonly<Record<string, string>> = {
  rf_01: "Pembatalan pasien",
  rf_04: "Tenaga kesehatan tidak hadir",
  rf_05: "Dibatalkan rekanan",
  rf_06: "Tenaga home visit tidak datang",
  rf_07: "Gangguan platform",
  rf_08: "Ditolak atau dibatalkan outlet",
  rf_09: "Kurir gagal mengirim",
  rf_10: "Barang rusak atau tidak sesuai",
  rf_12: "Pembayaran ganda",
  rf_13: "Dibayar setelah kedaluwarsa",
  rf_14: "Nominal berbeda",
  rf_15: "Outlet tidak menyerahkan ke kurir",
  rf_16: "Barang tidak sampai",
  rf_17: "Keberatan status pasien tidak hadir",
  rf_18: "Belum diterima sistem rekanan",
};

/** "RF-05 · Dibatalkan rekanan"; kode di luar pola tampil apa adanya. */
export function labelKasus(kode: string): string {
  const m = /^rf_(\d{2})$/.exec(kode);
  const nama = KASUS[kode];
  if (m?.[1] === undefined || nama === undefined) return kode;
  return `RF-${m[1]} · ${nama}`;
}

/** Kelompok penanggung kewajiban rekanan (PRD §3.5 AB-34). */
const KELOMPOK: Readonly<Record<string, string>> = {
  patient_cancellation: "Pembatalan pasien",
  partner_cause: "Penyebab rekanan",
  platform_cause: "Penyebab platform",
};

export const labelKelompok = (k: string): string => KELOMPOK[k] ?? k;

/**
 * Keterangan alasan status terakhir. `pb_19_elapsed` = tanpa konfirmasi penyedia melewati PB-19 (AB-35); kode lain
 * (mis. kode galat penyedia) tampil sebagai kode, tidak diterjemahkan dengan tebakan.
 */
export function labelAlasan(kode: string | null | undefined): string | null {
  if (kode === null || kode === undefined || kode === "") return null;
  if (kode === "pb_19_elapsed") return "Tanpa konfirmasi setelah PB-19";
  return `Kode alasan: ${kode}`;
}

/** Batas rujukan bukti sama dengan API (`evidence_reference` maks 128). */
export const BATAS_RUJUKAN = 128;

/** Deretan angka berturut-turut terpanjang yang diterima API; 10 atau lebih menyerupai nomor rekening (ADR-005). */
const DERET_ANGKA_MAKS = 9;

export const PESAN_MIRIP_REKENING = "Tulis nomor referensi transfer, bukan nomor rekening. Rujukan tidak boleh memuat 10 angka atau lebih berturut-turut.";

/**
 * Pemeriksaan rujukan bukti di browser, sama dengan aturan API (`refund_finance::evidence_reference`): wajib, kode
 * ASCII tanpa spasi 1-128 karakter, dan tanpa 10 angka atau lebih berturut-turut. Nilai yang menyerupai nomor rekening
 * ditolak sebelum dikirim, supaya tidak pernah meninggalkan browser. Validasi sebenarnya tetap di API.
 */
export function periksaRujukan(nilai: string): string | null {
  const v = nilai.trim();
  if (v === "") return "Isi nomor referensi bukti, misalnya TRF-270305-0042.";
  if (v.length > BATAS_RUJUKAN || !/^[!-~]+$/.test(v)) return "Rujukan berupa kode tanpa spasi, paling banyak 128 karakter.";
  let deret = 0;
  for (const c of v) {
    deret = c >= "0" && c <= "9" ? deret + 1 : 0;
    if (deret > DERET_ANGKA_MAKS) return PESAN_MIRIP_REKENING;
  }
  return null;
}
