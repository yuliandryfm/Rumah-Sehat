import type { BadgeTone } from "@rs/ui";

export { formatRupiah } from "../katalog/model.ts";

/** Kode kasus refund di API (PRD §3.5; DD A14.1 `refund_case`). */
export const KASUS = ["rf_12", "rf_13", "rf_14"] as const;
export type KodeKasus = (typeof KASUS)[number];

interface InfoKasus {
  readonly label: string;
  /** Satu kalimat: mengapa dana ini harus dikembalikan. */
  readonly arti: string;
  readonly rf: string;
  readonly tone: BadgeTone;
}

/**
 * Kasus refund dana yang tidak menjadi pembayaran pesanan (PRD §3.5, US-802 AC3, AC5, AC6). Teks dipilih dari kode,
 * bukan dari isi respons. Nominal yang dikembalikan untuk ketiganya = seluruh dana yang diterima.
 */
const INFO_KASUS: Readonly<Record<KodeKasus, InfoKasus>> = {
  rf_12: {
    label: "Pembayaran ganda",
    arti: "Pesanan sudah dibayar lewat pembayaran lain; dana ini pembayaran kedua.",
    rf: "RF-12",
    tone: "warning",
  },
  rf_13: {
    label: "Dibayar setelah kedaluwarsa",
    arti: "Dana masuk setelah batas bayar habis dan jadwal tidak tersedia lagi; pesanan tidak dikonfirmasi.",
    rf: "RF-13",
    tone: "warning",
  },
  rf_14: {
    label: "Nominal berbeda",
    arti: "Nominal dana tidak sama dengan tagihan; pesanan tidak dikonfirmasi dan menjadi kedaluwarsa.",
    rf: "RF-14",
    tone: "danger",
  },
};

const KASUS_TIDAK_DIKENAL: InfoKasus = {
  label: "Kasus tidak dikenal",
  arti: "Muat ulang halaman; bila tetap, laporkan ke tim teknis.",
  rf: "-",
  tone: "neutral",
};

export const infoKasus = (k: string): InfoKasus => (KASUS.includes(k as KodeKasus) ? INFO_KASUS[k as KodeKasus] : KASUS_TIDAK_DIKENAL);

/** Saringan kasus di halaman: `semua` atau satu kode kasus. */
export type Saringan = "semua" | KodeKasus;

export const SARINGAN: readonly { readonly kunci: Saringan; readonly label: string }[] = [
  { kunci: "semua", label: "Semua" },
  { kunci: "rf_12", label: INFO_KASUS.rf_12.label },
  { kunci: "rf_13", label: INFO_KASUS.rf_13.label },
  { kunci: "rf_14", label: INFO_KASUS.rf_14.label },
];

const JENIS_PESANAN: Readonly<Record<string, string>> = {
  consultation: "Konsultasi online",
  clinic_registration: "Pendaftaran klinik",
  lab_registration: "Pendaftaran lab",
  home_visit: "Home visit",
  product: "Pembelian produk",
};

export const labelJenisPesanan = (k: string): string => JENIS_PESANAN[k] ?? k;

/** Status pesanan (PRD §3.6) yang mungkin dimiliki pesanan berdana tidak tertangkap; lainnya tampil sebagai kode. */
const STATUS_PESANAN: Readonly<Record<string, string>> = {
  awaiting_payment: "Menunggu pembayaran",
  confirmed: "Terkonfirmasi",
  paid: "Dibayar",
  expired: "Kedaluwarsa",
  cancelled_by_patient: "Dibatalkan pasien",
  cancelled_by_partner: "Dibatalkan rekanan",
  cancelled_by_system: "Dibatalkan sistem",
  checked_in: "Check-in",
  in_progress: "Berlangsung",
  completed: "Selesai",
  patient_no_show: "Pasien tidak hadir",
  health_worker_no_show: "Tenaga kesehatan tidak hadir",
};

export const labelStatusPesanan = (s: string): string => STATUS_PESANAN[s] ?? s;

/**
 * Nama metode dari kode DOKU Checkout: `QRIS`, `VIRTUAL_ACCOUNT_<BANK>` → "Virtual account <BANK>", kartu kredit;
 * kode lain tampil apa adanya (tidak ditebak).
 */
export function labelMetode(kode: string): string {
  if (kode === "QRIS") return "QRIS";
  if (kode === "CREDIT_CARD") return "Kartu kredit";
  const va = /^VIRTUAL_ACCOUNT_(.+)$/.exec(kode);
  if (va?.[1] !== undefined) return `Virtual account ${va[1].replace(/_/g, " ")}`;
  return kode;
}

/** Penyedia: DOKU simulasi ditandai jelas supaya tidak dikira dana sungguhan (KEPUTUSAN-1773). */
export const simulasi = (penyedia: string): boolean => penyedia === "doku_simulation";
