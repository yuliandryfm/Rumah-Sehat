/** Model layar Akun pasien (US-207 AC1, AC4). Kode status sama dengan API (`/backoffice/v1/patient-account-searches`). */

export type StatusAkunPasien = "pending_activation" | "active" | "inactive";

/**
 * Keadaan penonaktifan akun nonaktif (API `deactivation_state`): `processing` = masih diproses, `completed` = login
 * ditutup dan setiap sesi diakhiri, `incomplete` = gagal atau ditolak sehingga sesi lama belum pasti diakhiri.
 */
export type KeadaanPenonaktifan = "processing" | "completed" | "incomplete";

/**
 * Keadaan atur ulang verifikasi WhatsApp terakhir (API `factor_reset.state`, US-207 AC5): `awaiting_confirmation` =
 * tautan konfirmasi 60 menit dikirim ke email akun dan belum dibuka (nomor lama tetap berlaku), `expired` = tidak dibuka
 * tanpa perubahan, `processing` = tautan dibuka dan sistem sedang mengatur ulang, `completed` = nomor lama dihapus, sesi
 * diakhiri, dan tautan pendaftaran nomor baru terkirim, `failed` = ditolak atau gagal.
 */
export type KeadaanAturUlang = "none" | "awaiting_confirmation" | "expired" | "processing" | "completed" | "failed";

export interface AturUlangVerifikasi {
  readonly state: KeadaanAturUlang;
  readonly requested_at: string | null;
  readonly expires_at: string | null;
}

export interface AkunPasien {
  readonly account_id: string;
  readonly email: string;
  readonly full_name: string | null;
  readonly status: StatusAkunPasien;
  readonly status_reason: string | null;
  readonly status_changed_at: string;
  readonly registered_at: string;
  readonly anonymized: boolean;
  /** Hanya untuk akun nonaktif; selain itu `null`. */
  readonly deactivation_state: KeadaanPenonaktifan | null;
  /** Atur ulang verifikasi WhatsApp terakhir (US-207 AC5). */
  readonly factor_reset: AturUlangVerifikasi;
}

export const LABEL_STATUS_PASIEN: Record<StatusAkunPasien, string> = {
  pending_activation: "Pendaftaran belum selesai",
  active: "Aktif",
  inactive: "Nonaktif",
};

export const NADA_STATUS_PASIEN = {
  pending_activation: "warning",
  active: "success",
  inactive: "neutral",
} as const;

/** Aksi yang tersedia untuk satu akun; `tidak-ada` = tanpa aksi, dengan keterangan pengganti. */
export type AksiAkun =
  | { readonly jenis: "nonaktifkan" }
  | { readonly jenis: "nonaktifkan-lagi" }
  | { readonly jenis: "aktifkan" }
  | { readonly jenis: "tidak-ada"; readonly keterangan: string };

/**
 * Aksi per status (aturan sebenarnya ditegakkan API): akun aktif dinonaktifkan; akun nonaktif diaktifkan kembali hanya
 * bila penonaktifannya tuntas, dan dinonaktifkan lagi bila penonaktifannya tidak tuntas (review keamanan US-207).
 */
export function aksiAkun(a: AkunPasien): AksiAkun {
  if (a.status === "active") return { jenis: "nonaktifkan" };
  if (a.status === "inactive") {
    if (a.deactivation_state === "incomplete") return { jenis: "nonaktifkan-lagi" };
    if (a.anonymized) {
      return { jenis: "tidak-ada", keterangan: "Data akun sudah dianonimkan, jadi akun tidak dapat diaktifkan kembali." };
    }
    if (a.deactivation_state === "processing") {
      return {
        jenis: "tidak-ada",
        keterangan: "Penonaktifan masih diproses. Muat ulang sesaat lagi untuk mengaktifkan kembali.",
      };
    }
    return { jenis: "aktifkan" };
  }
  return { jenis: "tidak-ada", keterangan: "Pasien belum menyelesaikan pendaftaran, jadi akun belum dapat dinonaktifkan." };
}

/** Format email sederhana untuk umpan balik cepat; validasi sebenarnya di API (422). */
const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;

/** Pencarian hanya dengan email lengkap (tanpa pencarian sebagian, supaya daftar pasien tidak dapat ditelusuri). */
export function periksaEmail(email: string): string | null {
  return EMAIL.test(email.trim()) ? null : "Masukkan email akun pasien secara lengkap, misalnya nama@contoh.com.";
}

/** Batas alasan sama dengan API (`reason` maks 500). */
export const BATAS_ALASAN = 500;

const FORMAT_WAKTU = new Intl.DateTimeFormat("id-ID", {
  day: "numeric",
  month: "long",
  year: "numeric",
  hour: "2-digit",
  minute: "2-digit",
  timeZone: "Asia/Jakarta",
});

/** Waktu RFC 3339 dalam WIB; nilai tidak terbaca ditampilkan apa adanya. */
export function waktuWib(iso: string): string {
  const t = new Date(iso);
  return Number.isNaN(t.getTime()) ? iso : `${FORMAT_WAKTU.format(t)} WIB`;
}

/** Ringkasan keadaan atur ulang verifikasi WhatsApp untuk kartu akun; `null` = belum pernah (tanpa baris). */
export function ringkasAturUlang(r: AturUlangVerifikasi): {
  readonly nada: "info" | "warning" | "success" | "neutral";
  readonly label: string;
  readonly isi: string;
} | null {
  switch (r.state) {
    case "none":
      return null;
    case "awaiting_confirmation":
      return {
        nada: "info",
        label: "Menunggu konfirmasi pasien",
        isi: `Tautan konfirmasi dikirim ke email akun dan berlaku sampai ${r.expires_at === null ? "-" : waktuWib(r.expires_at)}. Nomor WhatsApp lama tetap berlaku sampai pasien membuka tautan itu.`,
      };
    case "expired":
      return {
        nada: "neutral",
        label: "Tautan kedaluwarsa",
        isi: "Pasien tidak membuka tautan dalam 60 menit, jadi tidak ada yang berubah. Kirim tautan baru bila pasien masih membutuhkannya.",
      };
    case "processing":
      return {
        nada: "info",
        label: "Sedang diproses",
        isi: "Pasien sudah membuka tautan. Sistem sedang menghapus nomor lama, mengakhiri semua sesi, dan mengirim tautan pendaftaran nomor baru.",
      };
    case "completed":
      return {
        nada: "success",
        label: "Tautan nomor baru terkirim",
        isi: "Nomor lama dan kode pemulihan sudah dihapus dan semua sesi diakhiri. Pasien mendaftarkan nomor baru lewat email kedua setelah memasukkan password akunnya.",
      };
    case "failed":
      return {
        nada: "warning",
        label: "Gagal diproses",
        isi: "Atur ulang tidak dapat diselesaikan sistem. Kirim tautan baru bila pasien masih membutuhkannya; bila gagal lagi, laporkan ke tim teknis.",
      };
  }
}

/**
 * Tombol atur ulang verifikasi WhatsApp (US-207 AC5): hanya Layanan Pelanggan, hanya akun aktif, dan tidak saat
 * proses sebelumnya masih berjalan. Aturan sebenarnya ditegakkan API (Super Admin dijawab 403).
 */
export function aksiAturUlang(a: AkunPasien, layananPelanggan: boolean): "mulai" | "kirim-ulang" | null {
  if (!layananPelanggan || a.status !== "active" || a.factor_reset.state === "processing") return null;
  return a.factor_reset.state === "awaiting_confirmation" ? "kirim-ulang" : "mulai";
}
