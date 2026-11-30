import type { BackofficeComponents } from "@rs/api-client";

type S = BackofficeComponents["schemas"];
export type ItemKeluhan = S["TicketSummaryDto"];
export type DetailKeluhan = S["StaffTicketDto"];
export type PesanKeluhan = S["StaffMessageDto"];
export type StatusTiket = S["TicketStatusDto"];

/** Nama status persis seperti di PRD US-1104 AC1. */
export const LABEL_STATUS: Record<StatusTiket, string> = {
  new: "Baru",
  in_progress: "Diproses",
  awaiting_patient: "Menunggu pasien",
  closed: "Selesai",
};

export const URUTAN_STATUS: readonly StatusTiket[] = ["new", "in_progress", "awaiting_patient", "closed"];

/** Nada badge: Baru menarik perhatian, Selesai netral. */
export const NADA_STATUS: Record<StatusTiket, "info" | "warning" | "success" | "neutral"> = {
  new: "info",
  in_progress: "warning",
  awaiting_patient: "neutral",
  closed: "success",
};

/** Kategori pengajuan pasien (US-1103 AC1). */
export const LABEL_KATEGORI: Record<string, string> = {
  service: "Layanan",
  payment: "Pembayaran",
  account: "Akun",
  other: "Lainnya",
};

export const LABEL_PENULIS: Record<string, string> = {
  patient: "Pasien",
  rs_admin: "Layanan Pelanggan",
  partner_response_record: "Tanggapan rekanan (dicatat Layanan Pelanggan)",
};

export const LABEL_PELAKU: Record<string, string> = {
  patient: "Pasien",
  rs_admin: "Layanan Pelanggan",
};

/**
 * Perubahan status yang ditawarkan di layar. Sama dengan tabel transisi API (`ComplaintRules`): dari Baru,
 * Diproses, atau Menunggu pasien ke Diproses, Menunggu pasien, atau Selesai (bukan status yang sama). Tiket Selesai
 * tidak dibuka staf; tiket itu dibuka kembali oleh balasan pasien dalam 7 hari (US-1104 AC3). API tetap
 * menolak transisi tidak sah (409); daftar ini hanya kemudahan tampilan.
 */
export function statusTujuan(dari: StatusTiket): readonly StatusTiket[] {
  if (dari === "closed") return [];
  return (["in_progress", "awaiting_patient", "closed"] as const).filter((s) => s !== dari);
}

/** Batas teks pesan (karakter), sama dengan validasi API. */
export const BATAS_TEKS = 2000;

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
export function uuidSah(v: string): boolean {
  return UUID.test(v.trim());
}

/** Waktu selalu berlabel WIB, format tetap supaya tidak bergantung zona peramban. */
export function formatWib(iso: string | null | undefined): string {
  if (iso === null || iso === undefined) return "-";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "-";
  const bagian = new Intl.DateTimeFormat("id-ID", {
    timeZone: "Asia/Jakarta",
    day: "numeric",
    month: "short",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  }).format(d);
  return `${bagian} WIB`;
}
