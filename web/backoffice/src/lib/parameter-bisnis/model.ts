/**
 * Teks tampilan parameter bisnis US-812 (PRD §3.7). Kode, lingkup, dan satuan berasal dari API (DD A6.3); berkas ini
 * hanya label. Tidak ada angka parameter di sini: nilai selalu dari server (nilai awal di migrasi).
 */

export type Satuan = "minute" | "hour" | "day" | "workday" | "count";

export interface InfoParameter {
  /** Kode PRD, misalnya "PB-01". */
  readonly pb: string;
  readonly label: string;
  /** Acuan waktu atau keterangan setelah nilai, misalnya "sebelum jadwal". */
  readonly acuan?: string;
  readonly catatan?: string;
}

/** Label per kode (PRD §3.7 kolom "Parameter"). */
export const INFO_PARAMETER: Readonly<Record<string, InfoParameter>> = {
  pb_01: { pb: "PB-01", label: "Batas pembatalan berbayar-kembali", acuan: "sebelum jadwal" },
  pb_02: { pb: "PB-02", label: "Toleransi keterlambatan pasien bergabung ke sesi konsultasi" },
  pb_03: { pb: "PB-03", label: "Toleransi tenaga kesehatan bergabung ke sesi konsultasi atau tiba di lokasi home visit" },
  pb_04: { pb: "PB-04", label: "Batas pengajuan klaim barang rusak atau tidak sesuai", acuan: "setelah status Diterima" },
  pb_05: { pb: "PB-05", label: "Batas waktu keputusan admin atas klaim refund" },
  pb_06: { pb: "PB-06", label: "Batas waktu outlet menerima pesanan sebelum refund otomatis", acuan: "setelah pembayaran" },
  pb_07: {
    pb: "PB-07",
    label: "Batas waktu pembayaran sebelum pesanan kedaluwarsa dan slot atau stok dilepas",
    catatan: "Dibatasi kemampuan payment gateway.",
  },
  pb_08: { pb: "PB-08", label: "Waktu pengingat jadwal", acuan: "sebelum jadwal" },
  pb_09: { pb: "PB-09", label: "Peringatan sebelum SIP berakhir", acuan: "sebelum tanggal berakhir" },
  pb_10: { pb: "PB-10", label: "Notifikasi antrean", acuan: "tersisa sebelum giliran" },
  pb_15: { pb: "PB-15", label: "Batas pengajuan klaim layanan terjadwal (RF-06, RF-07, RF-17)", acuan: "setelah jadwal berakhir" },
  pb_16: { pb: "PB-16", label: "Batas pemeriksaan Keuangan atas notifikasi pembayaran yang nominalnya tidak sama (RF-14)" },
  pb_17: { pb: "PB-17", label: "Batas outlet menyerahkan barang ke kurir (RF-15)", acuan: "sejak status Diproses outlet" },
  pb_18: { pb: "PB-18", label: "Batas status Dikirim tanpa kabar kurir sebelum pasien dapat mengajukan barang tidak sampai (RF-16)" },
  pb_19: { pb: "PB-19", label: "Batas refund Diproses tanpa konfirmasi penyedia sebelum menjadi Perlu dicek" },
  pb_20: { pb: "PB-20", label: "Batas Keuangan menetapkan penyebab RF-18 sebelum berlaku penyebab platform" },
};

/** Label lingkup (DD A6.3 `scope_key`). */
export const LABEL_LINGKUP: Readonly<Record<string, string>> = {
  consultation: "Konsultasi online",
  clinic_registration: "Pendaftaran klinik",
  lab_registration: "Pendaftaran lab",
  home_visit: "Home visit",
  reminder_1: "Pengingat pertama",
  reminder_2: "Pengingat kedua",
};

export const LABEL_SATUAN: Readonly<Record<Satuan, string>> = {
  minute: "menit",
  hour: "jam",
  day: "hari",
  workday: "hari kerja",
  count: "nomor",
};

/** Kelompok tampilan supaya Super Admin menemukan parameter menurut bidang kerjanya. Urut kode di dalam kelompok. */
export const KELOMPOK: readonly { readonly id: string; readonly judul: string; readonly kode: readonly string[] }[] = [
  { id: "pembatalan", judul: "Pembatalan dan pembayaran", kode: ["pb_01", "pb_07"] },
  { id: "jadwal", judul: "Sesi, jadwal, dan antrean", kode: ["pb_02", "pb_03", "pb_08", "pb_10"] },
  { id: "produk", judul: "Pesanan produk dan pengiriman", kode: ["pb_06", "pb_17", "pb_18"] },
  { id: "klaim", judul: "Klaim, refund, dan pemeriksaan Keuangan", kode: ["pb_04", "pb_05", "pb_15", "pb_16", "pb_19", "pb_20"] },
  { id: "nakes", judul: "Tenaga kesehatan", kode: ["pb_09"] },
];

export function infoParameter(kode: string): InfoParameter {
  return INFO_PARAMETER[kode] ?? { pb: kode.toUpperCase(), label: kode };
}

/** Nama lengkap satu parameter dan lingkupnya, misalnya "Batas pembatalan berbayar-kembali: Home visit". */
export function namaParameter(kode: string, lingkup: string): string {
  const info = infoParameter(kode);
  return lingkup === "" ? info.label : `${info.label}: ${LABEL_LINGKUP[lingkup] ?? lingkup}`;
}

/** "48 jam", "3 hari kerja", "1.440 menit". */
export function formatNilai(nilai: number, satuan: Satuan): string {
  return `${new Intl.NumberFormat("id-ID").format(nilai)} ${LABEL_SATUAN[satuan]}`;
}

/** Batas atas teknis sama dengan server (bilangan bulat 32-bit positif); bukan batas bisnis. */
export const NILAI_MAKS = 2_147_483_647;

/**
 * Isian nilai: bilangan bulat lebih dari nol, boleh dengan pemisah ribuan titik ("1.440"). Kosong, nol, negatif,
 * pecahan, atau teks lain = `undefined` (US-812 AC3).
 */
export function uraiNilai(v: string): number | undefined {
  const t = v.trim().replace(/\./g, "");
  if (!/^\d+$/.test(t)) return undefined;
  const n = Number(t);
  if (!Number.isSafeInteger(n) || n <= 0 || n > NILAI_MAKS) return undefined;
  return n;
}
