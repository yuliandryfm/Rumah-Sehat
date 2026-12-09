import type { BadgeTone } from "@rs/ui";
import { formatWib } from "../verifikasi/model.ts";
import type { StatusUndangan, UndanganPeserta } from "./klien.ts";

/**
 * Nama status undangan peserta (US-1908 AC6-AC8: terkirim, diterima, ditolak, gagal kirim, kedaluwarsa) ditambah status
 * sebelum terkirim. Nada badge `[USULAN-DESAIN]`: Diterima = sukses; Gagal kirim = bahaya; Kedaluwarsa = peringatan;
 * Terkirim dan Menunggu dikirim = info; lainnya netral. Badge selalu bersimbol dan bertulisan, bukan warna saja.
 */
export const LABEL_STATUS_UNDANGAN: Record<StatusUndangan, { readonly label: string; readonly tone: BadgeTone }> = {
  not_sent: { label: "Belum dikirim", tone: "neutral" },
  no_email: { label: "Tanpa email", tone: "neutral" },
  queued: { label: "Menunggu dikirim", tone: "info" },
  sent: { label: "Terkirim", tone: "info" },
  expired: { label: "Kedaluwarsa", tone: "warning" },
  send_failed: { label: "Gagal kirim", tone: "danger" },
  accepted: { label: "Diterima", tone: "success" },
  declined: { label: "Ditolak", tone: "neutral" },
  cancelled: { label: "Dibatalkan", tone: "neutral" },
};

const TIDAK_DIKENAL = { label: "Status belum diketahui", tone: "neutral" } as const;

export function labelStatusUndangan(status: string): { readonly label: string; readonly tone: BadgeTone } {
  return Object.hasOwn(LABEL_STATUS_UNDANGAN, status)
    ? LABEL_STATUS_UNDANGAN[status as StatusUndangan]
    : TIDAK_DIKENAL;
}

/**
 * Keterangan singkat di bawah badge: apa yang terjadi berikutnya, tanpa data akun pasien (AC8). `null` = tanpa
 * keterangan.
 */
export function keteranganUndangan(u: UndanganPeserta, statusPesanan: string): string | null {
  switch (u.status) {
    case "not_sent":
      return statusPesanan === "awaiting_payment" ? "Dikirim otomatis setelah pesanan lunas" : "Sedang disiapkan";
    case "no_email":
      return "Peserta ini tidak punya email di daftar pesanan";
    case "queued":
      return "Segera dikirim ke email peserta";
    case "sent":
      return u.expires_at === null || u.expires_at === undefined ? null : `Berlaku sampai ${formatWib(u.expires_at)}`;
    case "expired":
      return "Belum dijawab sampai batas berlaku";
    case "send_failed":
      return "Email tidak dapat dikirim";
    case "accepted":
      return "Akun peserta sudah tertaut";
    case "declined":
      return "Peserta menolak undangan";
    case "cancelled":
      return "Pesanan tidak lagi memenuhi syarat";
    default:
      return null;
  }
}

/** Teks tombol: "Kirim undangan" bila belum pernah dikirim, selain itu "Kirim ulang". */
export function teksTombolUndangan(u: UndanganPeserta): string {
  return u.status === "not_sent" ? "Kirim undangan" : "Kirim ulang";
}
