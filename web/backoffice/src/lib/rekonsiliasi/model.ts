import type { BadgeTone } from "@rs/ui";

export { formatRupiah } from "../katalog/model.ts";

/** Rute detail putaran rekonsiliasi. */
export const ruteRekonsiliasi = (id: string): string => `/rekonsiliasi-pembayaran/${id}`;

/** Tingkat temuan (US-1924; ADR-036 butir 8: dana tanpa notifikasi = peringatan tinggi). Tidak dikenal = netral. */
const TINGKAT: Readonly<Record<string, { readonly label: string; readonly tone: BadgeTone }>> = {
  high: { label: "Tinggi", tone: "danger" },
  warning: { label: "Perlu dicek", tone: "warning" },
  info: { label: "Catatan", tone: "neutral" },
};

export const labelTingkat = (s: string): { readonly label: string; readonly tone: BadgeTone } =>
  TINGKAT[s] ?? { label: "Tidak dikenal", tone: "neutral" };

/** Judul singkat dan arti setiap temuan, dari kode (bukan teks server). */
const TEMUAN: Readonly<Record<string, { readonly judul: string; readonly arti: string }>> = {
  gateway_pending: { judul: "Belum dibayar", arti: "Payment gateway belum mencatat pembayaran. Tidak ada tindakan." },
  gateway_not_paid: { judul: "Tidak dibayar", arti: "Pembayaran gagal, kedaluwarsa, atau dibatalkan di payment gateway. Tidak ada dana masuk." },
  gateway_refunded: {
    judul: "Dana dikembalikan",
    arti: "Payment gateway menyatakan dana percobaan ini dikembalikan. Periksa di dasbor payment gateway.",
  },
  status_check_failed: {
    judul: "Cek status gagal",
    arti: "Payment gateway tidak dapat dihubungi atau jawabannya tidak terbaca. Dicek lagi pada putaran berikutnya.",
  },
  settled_without_notification: {
    judul: "Dana tanpa notifikasi, invoice dilunasi",
    arti: "Dana ditemukan lewat cek status walau notifikasi tidak diterima. Invoice dilunasi sekali lewat jalur yang sama dengan notifikasi.",
  },
  receipt_without_notification: {
    judul: "Dana tanpa notifikasi, perlu ditangani",
    arti: "Dana ditemukan lewat cek status tetapi tidak melunasi invoice (nominal berbeda, dana kedua, atau sesudah pesanan dibatalkan). Status invoice tidak berubah.",
  },
  already_recorded: { judul: "Sudah tercatat", arti: "Dana ini sudah tercatat lebih dulu dari notifikasi. Tidak ada pelunasan ganda." },
  settlement_failed: {
    judul: "Dana belum dapat dicatat",
    arti: "Payment gateway menyatakan dibayar tetapi pencatatan gagal. Dicoba lagi pada putaran berikutnya; periksa bila berulang.",
  },
  fee_matched: { judul: "Biaya sesuai tarif", arti: "Biaya aktual payment gateway sama dengan tarif yang dikunci saat bayar." },
  fee_difference: {
    judul: "Biaya berbeda dari tarif",
    arti: "Biaya aktual payment gateway berbeda dari tarif yang dikunci. Tagihan HR dan bagian klinik tidak diubah.",
  },
  fee_unavailable: { judul: "Biaya aktual belum tersedia", arti: "Laporan biaya payment gateway belum tersedia untuk transaksi ini." },
};

export const temuan = (kode: string): { readonly judul: string; readonly arti: string } =>
  TEMUAN[kode] ?? { judul: "Temuan tidak dikenal", arti: "Muat ulang halaman; bila tetap, laporkan ke tim teknis." };

/** Status percobaan dan status payment gateway (UP-80 percobaan, status cek status). */
const STATUS: Readonly<Record<string, string>> = {
  created: "Dibuat",
  instruction_issued: "Menunggu pembayaran",
  captured: "Lunas",
  expired: "Kedaluwarsa",
  failed: "Gagal",
  pending: "Belum dibayar",
  paid: "Dibayar",
  cancelled: "Dibatalkan",
  refunded: "Dikembalikan",
  unknown: "Tidak dikenal",
};

export const labelStatus = (s: string | null | undefined): string => (s === null || s === undefined ? "-" : (STATUS[s] ?? s));

/**
 * Nama metode pembayaran untuk Keuangan (TD-2502): `method_name` = nama tarif terkunci percobaan, yang dilihat HR saat
 * memilih. Kode metode hanya cadangan bila nama kosong (tidak terjadi menurut kontrak API, tetapi kode lebih berguna
 * daripada sel kosong).
 */
export const namaMetode = (i: { readonly method_code: string; readonly method_name?: string | null }): string => {
  const nama = i.method_name?.trim() ?? "";
  return nama === "" ? i.method_code : nama;
};

export const labelPemicu = (s: string): string => (s === "scheduled" ? "Job harian" : s === "manual" ? "Dijalankan Keuangan" : s);

/** Penyedia: DOKU simulasi ditandai jelas supaya tidak dikira dana sungguhan (KEPUTUSAN-1773). */
export const labelPenyedia = (s: string): { readonly label: string; readonly simulasi: boolean } =>
  s === "doku_simulation" ? { label: "DOKU simulasi", simulasi: true } : s === "doku" ? { label: "DOKU", simulasi: false } : { label: s, simulasi: false };

/** Selisih biaya bertanda: `+Rp440` (DOKU memotong lebih besar) atau `-Rp440`. */
export function formatSelisih(n: number): string {
  const digit = String(Math.abs(Math.trunc(n))).replace(/\B(?=(\d{3})+(?!\d))/g, ".");
  return `${n > 0 ? "+" : n < 0 ? "-" : ""}Rp${digit}`;
}

/** Ringkasan tingkat tertinggi putaran untuk penanda daftar. */
export function ringkasTingkat(high: number, warning: number): { readonly label: string; readonly tone: BadgeTone } {
  if (high > 0) return { label: `${String(high)} tinggi`, tone: "danger" };
  if (warning > 0) return { label: `${String(warning)} perlu dicek`, tone: "warning" };
  return { label: "Bersih", tone: "success" };
}
