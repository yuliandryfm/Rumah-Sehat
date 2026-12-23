import type { BadgeTone } from "@rs/ui";
import { formatWib } from "../verifikasi/model.ts";
import type { RingkasanUndangan, SaringanUndangan, StatusUndangan, UndanganPeserta } from "./klien.ts";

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

/** Status yang termasuk "Perlu tindakan" (TD-1360): gagal kirim dan kedaluwarsa, keduanya dapat dikirim ulang. */
export const STATUS_PERLU_TINDAKAN: readonly StatusUndangan[] = ["send_failed", "expired"];

/**
 * Urutan chip status di ringkasan tab Peserta (TD-1360) `[USULAN-DESAIN]`: yang perlu ditindaklanjuti dulu, lalu yang
 * sedang berjalan, lalu yang selesai.
 */
const URUTAN_CHIP_STATUS: readonly StatusUndangan[] = [
  "send_failed",
  "expired",
  "queued",
  "sent",
  "accepted",
  "declined",
  "not_sent",
  "no_email",
  "cancelled",
];

/** Satu chip ringkasan sekaligus saringan. `kunci` `null` = Semua peserta; `tone` `null` = tanpa simbol status. */
export interface ChipUndangan {
  readonly kunci: SaringanUndangan | null;
  readonly label: string;
  readonly jumlah: number;
  readonly tone: BadgeTone | null;
}

/**
 * Chip ringkasan status undangan (TD-1360): "Perlu tindakan" selalu pertama (simbol peringatan bila ada, centang bila
 * nol), lalu "Semua", lalu status yang punya peserta (status bernilai nol disembunyikan kecuali sedang dipilih).
 */
export function chipUndangan(r: RingkasanUndangan, aktif: SaringanUndangan | null): readonly ChipUndangan[] {
  const chip: ChipUndangan[] = [
    { kunci: "needs_action", label: "Perlu tindakan", jumlah: r.needs_action, tone: r.needs_action > 0 ? "warning" : "success" },
    { kunci: null, label: "Semua", jumlah: r.total, tone: null },
  ];
  for (const s of URUTAN_CHIP_STATUS) {
    const jumlah = r[s];
    if (jumlah > 0 || aktif === s) chip.push({ kunci: s, label: LABEL_STATUS_UNDANGAN[s].label, jumlah, tone: LABEL_STATUS_UNDANGAN[s].tone });
  }
  return chip;
}

/** Jumlah peserta yang cocok dengan saringan menurut ringkasan; `null` = semua peserta. */
export function jumlahSaringan(r: RingkasanUndangan, saringan: SaringanUndangan | null): number {
  if (saringan === null) return r.total;
  return r[saringan];
}

/** Nama saringan untuk teks layar ("Perlu tindakan", "Gagal kirim", ...). */
export function labelSaringan(saringan: SaringanUndangan): string {
  return saringan === "needs_action" ? "Perlu tindakan" : labelStatusUndangan(saringan).label;
}

/**
 * Ringkasan sesudah status undangan satu peserta berubah dari `dari` ke `ke` di layar (kirim ulang), tanpa memuat ulang.
 * Server tetap sumber kebenaran pada pemuatan berikutnya.
 */
export function geserRingkasan(r: RingkasanUndangan, dari: StatusUndangan, ke: StatusUndangan): RingkasanUndangan {
  if (dari === ke) return r;
  const baru = { ...r, [dari]: Math.max(0, r[dari] - 1), [ke]: r[ke] + 1 };
  return { ...baru, needs_action: STATUS_PERLU_TINDAKAN.reduce((n, s) => n + baru[s], 0) };
}
