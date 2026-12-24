export { formatRupiah, labelJenisPesanan, labelMetode, labelStatusPesanan, simulasi } from "../refund-pasien/model.ts";

/** Jenis pesanan yang dapat disaring (kode API `order_kind`, DD A8.1). */
export const JENIS = ["consultation", "clinic_registration", "lab_registration", "home_visit", "product"] as const;

/** Status pesanan yang dapat dicapai sesudah pembayaran (kode API, PRD §3.6): "Menunggu pembayaran" dan "Kedaluwarsa" tidak ada. */
export const STATUS = [
  "confirmed",
  "checked_in",
  "in_progress",
  "completed",
  "cancelled_by_patient",
  "cancelled_by_partner",
  "cancelled_by_system",
  "patient_no_show",
  "health_worker_no_show",
] as const;

/** Selisih terbesar tanggal awal dan akhir di API: 365 hari = 366 hari kalender termasuk kedua ujung. */
export const BATAS_RENTANG_HARI = 365;

/** Baris terbanyak untuk ringkasan dan ekspor di API. */
export const BATAS_BARIS_EKSPOR = 5000;

/** Isian saringan; string kosong = semua. Tanggal `YYYY-MM-DD` (WIB). */
export interface Saringan {
  readonly dari: string;
  readonly sampai: string;
  readonly rekanan: string;
  readonly jenis: string;
  readonly status: string;
}

export const SARINGAN_KOSONG: Saringan = { dari: "", sampai: "", rekanan: "", jenis: "", status: "" };

const POLA_TANGGAL = /^(\d{4})-(\d{2})-(\d{2})$/;

/** Hari sejak epoch (UTC) untuk tanggal kalender `YYYY-MM-DD`; `null` bila bukan tanggal yang ada. */
function hariKe(tanggal: string): number | null {
  const m = POLA_TANGGAL.exec(tanggal);
  if (m === null) return null;
  const [t, b, h] = [Number(m[1]), Number(m[2]), Number(m[3])];
  const d = new Date(Date.UTC(t, b - 1, h));
  if (d.getUTCFullYear() !== t || d.getUTCMonth() !== b - 1 || d.getUTCDate() !== h) return null;
  return Math.round(d.getTime() / 86_400_000);
}

export interface GalatSaringan {
  readonly dari?: string;
  readonly sampai?: string;
}

/**
 * Pemeriksaan di layar sebelum meminta ke API (API memeriksa ulang): tanggal harus ada di kalender, tanggal akhir tidak
 * sebelum tanggal awal, rentang paling panjang 366 hari kalender (selisih {@link BATAS_RENTANG_HARI}). Pesan menyebut cara memperbaiki.
 */
export function periksaSaringan(s: Saringan): GalatSaringan {
  const galat: { dari?: string; sampai?: string } = {};
  const dari = s.dari === "" ? null : hariKe(s.dari);
  const sampai = s.sampai === "" ? null : hariKe(s.sampai);
  if (s.dari !== "" && dari === null) galat.dari = "Isi tanggal awal yang valid.";
  if (s.sampai !== "" && sampai === null) galat.sampai = "Isi tanggal akhir yang valid.";
  if (dari !== null && sampai !== null) {
    if (sampai < dari) galat.sampai = "Tanggal akhir tidak boleh sebelum tanggal awal.";
    else if (sampai - dari > BATAS_RENTANG_HARI) galat.sampai = "Rentang paling panjang 366 hari. Persempit periode.";
  }
  return galat;
}

/** Tanggal WIB (`YYYY-MM-DD`) dari instan `sekarang`. */
export function tanggalWib(sekarang: Date): string {
  return new Date(sekarang.getTime() + 7 * 3_600_000).toISOString().slice(0, 10);
}

/** Saringan awal: bulan berjalan menurut WIB (tanggal 1 sampai hari ini), semua rekanan, jenis, dan status. */
export function saringanAwal(sekarang: Date): Saringan {
  const hariIni = tanggalWib(sekarang);
  return { ...SARINGAN_KOSONG, dari: `${hariIni.slice(0, 8)}01`, sampai: hariIni };
}

/** Saringan tanpa isian kosong, untuk parameter kueri API. */
export function paramSaringan(s: Saringan): {
  from?: string;
  to?: string;
  partner_id?: string;
  order_kind?: string;
  status?: string;
} {
  return {
    ...(s.dari === "" ? {} : { from: s.dari }),
    ...(s.sampai === "" ? {} : { to: s.sampai }),
    ...(s.rekanan === "" ? {} : { partner_id: s.rekanan }),
    ...(s.jenis === "" ? {} : { order_kind: s.jenis }),
    ...(s.status === "" ? {} : { status: s.status }),
  };
}

/** Apakah dua saringan sama (untuk menandai saringan yang belum diterapkan). */
export const samaSaringan = (a: Saringan, b: Saringan): boolean =>
  a.dari === b.dari && a.sampai === b.sampai && a.rekanan === b.rekanan && a.jenis === b.jenis && a.status === b.status;

/** Waktu bayar untuk sel tabel: tanggal dan jam, selalu menurut WIB dan berlabel WIB. */
export function waktuBayar(iso: string): { readonly tanggal: string; readonly jam: string } {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return { tanggal: "-", jam: "" };
  const f = (o: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat("id-ID", { timeZone: "Asia/Jakarta", ...o }).format(d);
  return {
    tanggal: f({ day: "numeric", month: "short", year: "numeric" }),
    jam: `${f({ hour: "2-digit", minute: "2-digit", hourCycle: "h23" })} WIB`,
  };
}
