/**
 * Label tampilan pemantauan integrasi rekanan (US-1405, D-C09). Aturan yang mengikat (status yang dapat dipilih, panjang
 * alasan, batas 30 menit Terganggu) tetap di API Rust; di sini hanya teks, nada badge, dan validasi kemudahan.
 */
import type { BadgeTone } from "@rs/ui";
import { labelIntegrasi, type StatusIntegrasi } from "../pendaftaran-rekanan/model.ts";

export type { StatusIntegrasi };

/** Panjang alasan ubah status (karakter setelah dipangkas), sama dengan server. */
export const BATAS_ALASAN = 500;

const NADA: Readonly<Record<StatusIntegrasi, BadgeTone>> = {
  not_started: "neutral",
  testing: "info",
  active: "success",
  disrupted: "danger",
  inactive: "neutral",
};

/** Badge bertulisan status integrasi (D-C09): label dan nada; nilai asing = netral apa adanya. */
export function badgeIntegrasi(v: string): { readonly label: string; readonly tone: BadgeTone } {
  return { label: labelIntegrasi(v), tone: (NADA as Record<string, BadgeTone>)[v] ?? "neutral" };
}

/** Keterangan pilihan status untuk admin. */
export const KET_STATUS: Readonly<Record<string, string>> = {
  testing: "Rekanan menguji di lingkungan uji. Rekanan tidak tampil untuk pasien.",
  active: "Semua skenario wajib lulus. Rekanan tampil untuk pasien bila syarat lain terpenuhi.",
  inactive: "Integrasi dihentikan. Rekanan tidak tampil untuk pasien dan pesan dari rekanan ditolak.",
};

const ARAH: Readonly<Record<string, string>> = {
  inbound: "Masuk dari rekanan",
  outbound_webhook: "Kirim ke rekanan",
  outbound_sync_check: "Cek ketersediaan",
};

export function labelArah(v: string): string {
  return ARAH[v] ?? v;
}

const PESAN: Readonly<Record<string, string>> = {
  slot_changes: "Perubahan slot",
  slot_snapshot: "Snapshot slot",
  corporate_attendance: "Kehadiran peserta korporat",
  registration_status: "Status pendaftaran",
  lab_result_file: "Slot unggah hasil lab",
  lab_result: "Hasil lab",
  availability_check: "Cek ketersediaan",
  order_paid: "Pesanan terbayar",
  order_cancelled: "Pembatalan pesanan",
  order_scheduled: "Jadwal pesanan",
  order_rescheduled: "Perubahan jadwal pesanan",
};

export function labelPesan(v: string): string {
  return PESAN[v] ?? v;
}

/** "21 Des 2026 14.20 WIB" (zona tetap WIB, tidak bergantung peramban). `null` = "Belum pernah". */
export function waktuWib(iso: string | null | undefined): string {
  if (iso === null || iso === undefined) return "Belum pernah";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "-";
  const s = new Intl.DateTimeFormat("id-ID", {
    timeZone: "Asia/Jakarta",
    day: "numeric",
    month: "short",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  }).format(d);
  return `${s} WIB`;
}

/** Lama dari `iso` sampai `acuan` ("31 m", "2 j 05 m", "3 hari"); `null` bila salah satu tidak ada atau tidak sah. */
export function lamaSejak(iso: string | null | undefined, acuan: string): string | null {
  if (iso === null || iso === undefined) return null;
  const a = new Date(iso).getTime();
  const b = new Date(acuan).getTime();
  if (Number.isNaN(a) || Number.isNaN(b)) return null;
  const m = Math.max(0, Math.floor((b - a) / 60_000));
  if (m >= 1440) return `${String(Math.floor(m / 1440))} hari`;
  if (m < 60) return `${String(m)} m`;
  return `${String(Math.floor(m / 60))} j ${String(m % 60).padStart(2, "0")} m`;
}

/** Validasi kemudahan alasan: kosong atau terlalu panjang. `null` = boleh dikirim. */
export function galatAlasan(alasan: string): string | null {
  const t = alasan.trim();
  if (t === "") return "Tulis alasan perubahan status.";
  // Dihitung per code point, sama dengan `chars().count()` di server.
  if (Array.from(t).length > BATAS_ALASAN) return `Alasan paling banyak ${String(BATAS_ALASAN)} karakter.`;
  return null;
}
