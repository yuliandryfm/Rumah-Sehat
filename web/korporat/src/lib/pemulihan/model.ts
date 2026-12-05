import type { BadgeTone } from "@rs/ui";
import type { StatusPemulihan } from "./klien.ts";

/**
 * Pemulihan akses HR di member area (A32-T15 P7a/P7b, rancangan §3.3, wireframe K02-3/K02-4). Teks dari rancangan
 * apa adanya; instruksi J1 verbatim ADR-032 butir 7.3.
 */

/** Halaman konfirmasi rekan (K-01): di bawah Tim HR, tanpa menu baru. Path dibagikan ke A32-T14 untuk email. */
export const JALUR_PEMULIHAN = "/kelola-hr/pemulihan-akses";

/** Login ulang paksa `max_age=0` (K-03, KEPUTUSAN-1040) lalu kembali ke halaman ini. */
export const URL_MASUK_ULANG = `/auth/login?reauth=1&return_to=${JALUR_PEMULIHAN}`;

/** Nama status ADR-032 butir 7.3 dan nada DG §5.6 (K-12, KEPUTUSAN-1010). */
export const LABEL_STATUS_PEMULIHAN: Record<StatusPemulihan, { readonly label: string; readonly tone: BadgeTone }> = {
  new: { label: "Baru", tone: "info" },
  awaiting_verification: { label: "Menunggu verifikasi", tone: "warning" },
  verified: { label: "Terverifikasi", tone: "info" },
  approved: { label: "Disetujui (masa tunggu)", tone: "success" },
};

/**
 * Konfirmasi rekan hanya diterima sebelum `verified` (rancangan R2.2, KEPUTUSAN-1070); tolak dan batal diterima di
 * keempat status terbuka. Hanya tampilan: server tetap penentu (`409 3005`).
 */
export const dapatDikonfirmasi = (s: StatusPemulihan): boolean => s === "new" || s === "awaiting_verification";

export const ALASAN_KONFIRMASI_TIDAK_TERSEDIA = "Permintaan ini sudah terverifikasi";

export const TEKS = {
  judulHalaman: "Permintaan pemulihan rekan",
  instruksiJ1:
    "Hubungi rekan Anda langsung lewat kanal yang Anda kenal (telepon atau pesan internal) dan pastikan ia sendiri yang mengajukan permintaan ini. Jangan konfirmasi hanya karena menerima email ini.",
  judulMenunggu: "Menunggu jawaban Anda",
  judulDikonfirmasi: "Sudah Anda konfirmasi",
  judulMilikSaya: "Permintaan atas akun Anda",
  kosong: "Tidak ada permintaan pemulihan rekan",
  kembaliTimHr: "Kembali ke Tim HR",
  bannerPemilik: "Ada permintaan pemulihan akses atas akun Anda",
  saranPemilik: "Bila bukan Anda yang mengajukan, atau Anda sudah dapat masuk lagi, batalkan permintaan ini.",
  batalkanPermintaan: "Batalkan permintaan",
  /** Judul panel konfirmasi pembatalan: judul halaman batal §3.2 dipakai ulang (KEPUTUSAN-1081). */
  judulPanelBatal: "Batalkan permintaan pemulihan akses?",
  yaBatalkan: "Ya, batalkan",
  lihatPermintaan: "Lihat permintaan",
  tolak: "Tolak",
  konfirmasi: "Konfirmasi",
  yaKonfirmasi: "Ya, konfirmasi",
  yaTolak: "Ya, tolak",
  judulPanelTolak: "Tolak permintaan ini?",
  dampakTolak: "Satu penolakan menghentikan permintaan, dan Verifikator akan menyelidikinya.",
  masukUlang: "Masuk ulang",
  penjelasanMasukUlang:
    "Untuk keamanan, masuk ulang dengan password dan kode WhatsApp, lalu tekan tombol sekali lagi.",
  /** TD-275: login ulang ditolak bila `auth_time` sudah lewat toleransi (KEPUTUSAN-1082). */
  bantuanMasukUlang:
    "Selesaikan langkah masuk tanpa jeda. Bila masuk gagal, buka lagi halaman ini lalu tekan tombol sekali lagi.",
  jawabanTercatat: "Jawaban Anda tercatat.",
  permintaanDibatalkan: "Permintaan dibatalkan.",
} as const;

export const judulPanelKonfirmasi = (pemohon: string): string =>
  `Konfirmasi bahwa ${pemohon} sendiri yang mengajukan permintaan ini?`;

export const teksBannerRekan = (n: number): string => `${String(n)} permintaan pemulihan rekan menunggu jawaban Anda`;
