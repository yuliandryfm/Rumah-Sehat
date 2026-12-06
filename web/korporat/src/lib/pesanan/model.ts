import type { BadgeTone } from "@rs/ui";
import type { StatusPesanan } from "./klien.ts";

/**
 * Nama status pesanan persis seperti PRD (UP-80, US-1906 AC2) dan nada badge usulan brief web korporat KR-25
 * (`[USULAN-DESAIN]`): Menunggu pembayaran = peringatan; Lunas, menunggu jadwal = info; Terjadwal = info;
 * Selesai = sukses; Dibatalkan = netral. Badge selalu bersimbol dan bertulisan (A1), bukan warna saja.
 */
export const LABEL_STATUS_PESANAN: Record<StatusPesanan, { readonly label: string; readonly tone: BadgeTone }> = {
  awaiting_payment: { label: "Menunggu pembayaran", tone: "warning" },
  paid_awaiting_schedule: { label: "Lunas, menunggu jadwal", tone: "info" },
  scheduled: { label: "Terjadwal", tone: "info" },
  completed: { label: "Selesai", tone: "success" },
  cancelled: { label: "Dibatalkan", tone: "neutral" },
};

/** Status yang belum dikenal klien (mis. nilai baru dari server): tidak ditebak, tampil netral. */
export const STATUS_TIDAK_DIKENAL = { label: "Status belum diketahui", tone: "neutral" } as const;

export function labelStatusPesanan(status: string): { readonly label: string; readonly tone: BadgeTone } {
  return Object.hasOwn(LABEL_STATUS_PESANAN, status)
    ? LABEL_STATUS_PESANAN[status as StatusPesanan]
    : STATUS_TIDAK_DIKENAL;
}

/** Lokasi pelaksanaan (KR-25: "On-site/Di rekanan"; US-1906 AC1); kode tidak dikenal = "-". */
export function labelLokasi(lokasi: string): string {
  if (lokasi === "onsite") return "On-site (di kantor perusahaan)";
  if (lokasi === "partner_site") return "Di rekanan";
  return "-";
}

/** Jumlah peserta untuk teks, misalnya `25 orang`. */
export const teksJumlahPeserta = (n: number): string => `${String(n)} orang`;

/** Rute detail pesanan; ID di-encode supaya tidak pernah membentuk jalur lain. */
export const rutePesanan = (id: string): string => `/pesanan/${encodeURIComponent(id)}`;
