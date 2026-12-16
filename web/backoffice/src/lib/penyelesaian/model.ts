import type { BadgeTone } from "@rs/ui";

/**
 * Label dan aturan tampilan catatan penyelesaian kasus khusus dan penutupan manual pesanan (US-1925). Nama jenis kasus
 * mengikuti AC1 (dana ganda, nominal berbeda, dana sesudah batal, split gagal, penyelesaian sesudah bayar); label adalah
 * DRAF (menunggu tinjauan Keuangan, pola TD-561). Kode dari server tidak berubah; kode tak dikenal tampil netral.
 */
export interface Label {
  readonly label: string;
  readonly tone: BadgeTone;
}

const NETRAL: Label = { label: "Status belum diketahui", tone: "neutral" };

export type JenisKasus = "duplicate_payment" | "amount_mismatch" | "after_cancellation" | "split_failed" | "post_payment_settlement";
export type PihakTerkait = "company" | "partner" | "gateway";

export const JENIS_KASUS: readonly { readonly kode: JenisKasus; readonly label: string }[] = [
  { kode: "duplicate_payment", label: "Dana ganda" },
  { kode: "amount_mismatch", label: "Nominal berbeda" },
  { kode: "after_cancellation", label: "Dana sesudah batal" },
  { kode: "split_failed", label: "Split ke klinik gagal" },
  { kode: "post_payment_settlement", label: "Penyelesaian sesudah bayar" },
];

export const PIHAK_TERKAIT: readonly { readonly kode: PihakTerkait; readonly label: string }[] = [
  { kode: "company", label: "Perusahaan" },
  { kode: "partner", label: "Klinik pelaksana" },
  { kode: "gateway", label: "Payment gateway" },
];

export function labelJenisKasus(kode: string): string {
  return JENIS_KASUS.find((j) => j.kode === kode)?.label ?? "Jenis belum diketahui";
}

export function labelPihak(kode: string): string {
  return PIHAK_TERKAIT.find((p) => p.kode === kode)?.label ?? "Pihak belum diketahui";
}

const STATUS_PERSETUJUAN: Record<string, Label> = {
  pending_approval: { label: "Menunggu persetujuan", tone: "warning" },
  approved: { label: "Disetujui", tone: "success" },
  rejected: { label: "Ditolak", tone: "danger" },
};

/** Status catatan atau pengajuan penutupan. */
export function labelPersetujuan(status: string): Label {
  return STATUS_PERSETUJUAN[status] ?? NETRAL;
}

const PENILAIAN: Record<string, { readonly label: string; readonly saran: JenisKasus }> = {
  amount_mismatch: { label: "Nominal berbeda dari tagihan", saran: "amount_mismatch" },
  duplicate_after_capture: { label: "Dana kedua untuk invoice Lunas", saran: "duplicate_payment" },
  after_cancellation: { label: "Dana untuk invoice atau pesanan Dibatalkan", saran: "after_cancellation" },
  manual_transfer_present: { label: "Invoice sudah dibayar transfer manual", saran: "duplicate_payment" },
};

/** Sebab kasus antrean (penerimaan dana yang tidak melunasi otomatis, US-1922 AC4). */
export function labelPenilaian(kode: string): string {
  return PENILAIAN[kode]?.label ?? "Sebab belum diketahui";
}

/** Jenis kasus yang diisikan lebih dulu saat mencatat dari antrean; Keuangan tetap dapat mengubahnya. */
export function saranJenisKasus(kode: string): JenisKasus | null {
  return PENILAIAN[kode]?.saran ?? null;
}

/** Batas teks ringkasan dan alasan (AC7: kosong atau lebih dari 1.000 karakter ditolak `1001`). */
export const BATAS_TEKS = 1000;

/** Pesan galat teks bebas; `null` bila sah. Panjang dihitung per karakter seperti server. */
export function periksaTeks(teks: string, wajib: string): string | null {
  const t = teks.trim();
  if (t === "") return wajib;
  if (Array.from(t).length > BATAS_TEKS) return `Maksimal ${String(BATAS_TEKS)} karakter.`;
  return null;
}

/** Sisa karakter untuk penghitung di bawah isian. */
export function sisaKarakter(teks: string): number {
  return BATAS_TEKS - Array.from(teks.trim()).length;
}

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const NOMOR_INVOICE = /^[A-Za-z0-9/._-]{1,40}$/;

function satu(v: string | string[] | undefined): string | null {
  return typeof v === "string" && v.trim() !== "" ? v.trim() : null;
}

/**
 * Isian awal formulir catat dari query string antrean. Hanya dipakai bila ID kasus berbentuk UUID; nilai yang bentuknya
 * tidak sah dibuang. Server tetap memvalidasi semuanya (invoice harus cocok dengan kasus).
 */
export function awalCatatan(q: Record<string, string | string[] | undefined>): {
  readonly kasus: string | null;
  readonly invoice: string | null;
  readonly nominal: number | null;
  readonly sebab: string | null;
} {
  const kasus = satu(q["kasus"]);
  if (kasus === null || !UUID.test(kasus)) return { kasus: null, invoice: null, nominal: null, sebab: null };
  const invoice = satu(q["invoice"]);
  const nominal = satu(q["nominal"]);
  const n = nominal !== null && /^\d{1,12}$/.test(nominal) ? Number(nominal) : null;
  const sebab = satu(q["sebab"]);
  return {
    kasus,
    invoice: invoice !== null && NOMOR_INVOICE.test(invoice) ? invoice : null,
    nominal: n !== null && n > 0 ? n : null,
    sebab: sebab !== null && Object.hasOwn(PENILAIAN, sebab) ? sebab : null,
  };
}
