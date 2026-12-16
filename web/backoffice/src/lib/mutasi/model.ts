import type { BadgeTone } from "@rs/ui";

/**
 * Label dan aturan tampilan mutasi bank dan pelunasan (US-1910). Label status mutasi/alokasi dan alasan adalah DRAF
 * (TD-561): kode dari server tetap, label menunggu tinjauan Keuangan. Status tidak dikenal tampil netral, tidak ditebak.
 */
export interface Label {
  readonly label: string;
  readonly tone: BadgeTone;
}

const NETRAL: Label = { label: "Status belum diketahui", tone: "neutral" };

const STATUS_CATATAN: Record<string, Label> = {
  pending_approval: { label: "Menunggu persetujuan", tone: "warning" },
  effective: { label: "Berlaku", tone: "success" },
  rejected: { label: "Ditolak", tone: "danger" },
  reversal_pending: { label: "Pembalik menunggu persetujuan", tone: "warning" },
  reversed: { label: "Dibalik", tone: "neutral" },
};

/** Status mutasi atau alokasi (sama untuk keduanya). */
export function labelStatusCatatan(status: string): Label {
  return STATUS_CATATAN[status] ?? NETRAL;
}

const ALOKASI_MUTASI: Record<string, Label> = {
  unallocated: { label: "Belum dialokasikan", tone: "warning" },
  needs_follow_up: { label: "Perlu tindak lanjut", tone: "danger" },
  fully_allocated: { label: "Habis dialokasikan", tone: "neutral" },
};

/** Penanda alokasi mutasi; hanya bermakna untuk mutasi Berlaku. */
export function labelAlokasiMutasi(state: string): Label {
  return ALOKASI_MUTASI[state] ?? NETRAL;
}

const PROGRES_BAYAR: Record<string, Label | null> = {
  unpaid: null,
  partially_paid: { label: "Dibayar sebagian", tone: "warning" },
  settled: null,
};

/** Penanda pembayaran invoice selain status UP-80 (`null` = tanpa penanda tambahan). */
export function labelProgresBayar(progress: string): Label | null {
  return PROGRES_BAYAR[progress] ?? null;
}

const STATUS_PESANAN: Record<string, Label> = {
  awaiting_payment: { label: "Menunggu pembayaran", tone: "warning" },
  paid_awaiting_schedule: { label: "Lunas, menunggu jadwal", tone: "success" },
  scheduled: { label: "Terjadwal", tone: "info" },
  completed: { label: "Selesai", tone: "neutral" },
  cancelled: { label: "Dibatalkan", tone: "neutral" },
  closed_manually: { label: "Ditutup manual", tone: "neutral" },
};

export function labelStatusPesanan(status: string): Label {
  return STATUS_PESANAN[status] ?? NETRAL;
}

export type KodeTolak = "not_on_statement" | "data_mismatch" | "other";
export type KodeBalik = "wrong_invoice" | "wrong_amount" | "wrong_entry_data" | "other";

/** Alasan menolak (label DRAF, TD-561). Urutan = urutan pilihan di layar. */
export const ALASAN_TOLAK: readonly { readonly kode: KodeTolak; readonly label: string }[] = [
  { kode: "not_on_statement", label: "Tidak ada di rekening koran" },
  { kode: "data_mismatch", label: "Data tidak cocok dengan rekening koran" },
  { kode: "other", label: "Lainnya" },
];

/** Alasan pembalik (label DRAF, TD-561). Pembalik mutasi tidak memakai "Salah invoice". */
export const ALASAN_BALIK: readonly { readonly kode: KodeBalik; readonly label: string; readonly untukMutasi: boolean }[] = [
  { kode: "wrong_invoice", label: "Salah invoice", untukMutasi: false },
  { kode: "wrong_amount", label: "Salah nominal", untukMutasi: true },
  { kode: "wrong_entry_data", label: "Data mutasi salah (tanggal, referensi, atau rekening)", untukMutasi: true },
  { kode: "other", label: "Lainnya", untukMutasi: true },
];

const SEMUA_ALASAN: Record<string, string> = Object.fromEntries([...ALASAN_TOLAK, ...ALASAN_BALIK].map((a) => [a.kode, a.label]));

export function labelAlasan(kode: string | null | undefined): string | null {
  if (kode === null || kode === undefined) return null;
  return SEMUA_ALASAN[kode] ?? "Alasan lain";
}

/** Judul langkah riwayat dari status asal dan tujuan (tanpa nama orang; TD-562). */
export function judulLangkah(objek: "Mutasi" | "Alokasi", dari: string | null | undefined, ke: string): string {
  if (dari === null || dari === undefined) return `${objek} dicatat`;
  if (dari === "pending_approval" && ke === "effective") return `${objek} disetujui`;
  if (dari === "pending_approval" && ke === "rejected") return `${objek} ditolak`;
  if (ke === "reversal_pending") return `Pembalik ${objek.toLowerCase()} dicatat`;
  if (dari === "reversal_pending" && ke === "reversed") return `Pembalik ${objek.toLowerCase()} disetujui`;
  if (dari === "reversal_pending" && ke === "effective") return `Pembalik ${objek.toLowerCase()} ditolak`;
  return `${objek}: ${labelStatusCatatan(ke).label}`;
}

/**
 * Mengurai isian Rupiah bulat dari teks ("3.090.000", "3090000", "Rp 3.090.000"). Selain digit, titik, spasi, dan
 * awalan "Rp" ditolak (`null`), termasuk sen (koma) dan tanda minus.
 */
export function uraiRupiah(teks: string): number | null {
  const t = teks.trim().replace(/^rp\s*/i, "");
  if (!/^\d{1,3}(\.\d{3})*$|^\d+$/.test(t.replace(/\s/g, ""))) return null;
  const n = Number(t.replace(/[.\s]/g, ""));
  return Number.isSafeInteger(n) ? n : null;
}

/** Ringkasan isian alokasi satu baris terhadap sisa tagihan invoice (Q2 = b: tidak boleh melebihi). */
export type HasilBaris =
  | { readonly jenis: "kosong" }
  | { readonly jenis: "tidak-valid" }
  | { readonly jenis: "pas" }
  | { readonly jenis: "kurang"; readonly kurang: number }
  | { readonly jenis: "lebih"; readonly maks: number };

export function nilaiBaris(nominal: number | null, sisaTagihan: number, teks: string): HasilBaris {
  if (teks.trim() === "") return { jenis: "kosong" };
  if (nominal === null || nominal <= 0) return { jenis: "tidak-valid" };
  if (nominal > sisaTagihan) return { jenis: "lebih", maks: sisaTagihan };
  if (nominal === sisaTagihan) return { jenis: "pas" };
  return { jenis: "kurang", kurang: sisaTagihan - nominal };
}

/**
 * Nama pengirim cocok dengan nama perusahaan invoice (cerminan aturan server `payer_matches_company`, KEPUTUSAN-1550):
 * huruf besar/kecil, spasi, tanda baca, dan bentuk badan usaha (PT, CV, Tbk, Persero, UD, Firma) diabaikan; nama pengirim di
 * rekening koran sering terpotong, jadi cukup salah satu awalan dari yang lain. Server tetap memutuskan (`3146`).
 */
const BENTUK_USAHA = new Set(["PT", "CV", "TBK", "PERSERO", "UD", "FIRMA"]);

function kunciNama(nama: string): string {
  return nama
    .toUpperCase()
    .split(/[^A-Z0-9]+/)
    .filter((t) => t !== "" && !BENTUK_USAHA.has(t))
    .join("");
}

export function pengirimCocok(pengirim: string, perusahaan: string): boolean {
  const a = kunciNama(pengirim);
  const b = kunciNama(perusahaan);
  if (a === "" || b === "") return false;
  return a.startsWith(b) || b.startsWith(a);
}

/** Tanggal hari ini menurut WIB (`YYYY-MM-DD`) untuk nilai awal tanggal valuta. */
export function hariIniWib(sekarang: Date = new Date()): string {
  const wib = new Date(sekarang.getTime() + 7 * 3600 * 1000);
  return wib.toISOString().slice(0, 10);
}
