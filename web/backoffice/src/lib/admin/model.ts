import { APLIKASI, type KodeAplikasi } from "../navigasi.ts";

/** Model layar kelola admin (US-208). Kode sub-peran sama dengan kode API (`/backoffice/v1/admin-accounts`). */

export type KodeSubPeran =
  | "super_admin"
  | "verifier"
  | "customer_service"
  | "finance"
  | "content"
  | "auditor"
  | "privacy_officer";

/** Urutan tampil sama dengan PRD US-208 AC1. */
export const SUB_PERAN_ADMIN: readonly { readonly kode: KodeSubPeran; readonly label: string }[] = [
  { kode: "super_admin", label: "Super Admin" },
  { kode: "verifier", label: "Verifikator" },
  { kode: "customer_service", label: "Layanan Pelanggan" },
  { kode: "finance", label: "Keuangan" },
  { kode: "content", label: "Konten" },
  { kode: "auditor", label: "Auditor" },
  { kode: "privacy_officer", label: "Petugas PDP" },
];

export const labelSubPeran = (kode: string): string => SUB_PERAN_ADMIN.find((s) => s.kode === kode)?.label ?? kode;

/** Kode aplikasi Back Office (CR-063), sama dengan kode API (`apps`). */
export type KodeAplikasiAdmin = KodeAplikasi;

/** Pilihan aplikasi di form (urutan tampilan navigasi). */
export const APLIKASI_ADMIN: readonly { readonly kode: KodeAplikasi; readonly label: string; readonly deskripsi: string }[] = APLIKASI.map((a) => ({
  kode: a.kode,
  label: a.nama,
  deskripsi: a.deskripsi,
}));

export const labelAplikasi = (kode: string): string => APLIKASI_ADMIN.find((a) => a.kode === kode)?.label ?? kode;

/** Pemeriksaan sisi klien pilihan aplikasi (CR-063); aturan sebenarnya ditegakkan API (422 `apps`). */
export function periksaAplikasi(semula: readonly KodeAplikasi[] | null, dipilih: readonly KodeAplikasi[]): string | undefined {
  if (dipilih.length === 0) return "Pilih minimal satu aplikasi.";
  if (semula !== null && semula.length === dipilih.length && dipilih.every((k) => semula.includes(k))) {
    return "Aplikasi sama dengan yang sudah dipegang.";
  }
  return undefined;
}

/**
 * `pending_provisioning`: akun baru dicatat, pengguna Keycloak dan email undangan sedang disiapkan worker IdP (TD-102).
 * `invitation_cancelled`: undangan dibatalkan Super Admin (TD-653); baris hilang dari daftar setelah worker IdP selesai.
 */
export type StatusAdmin = "pending_provisioning" | "pending_activation" | "active" | "inactive" | "invitation_cancelled";

export const LABEL_STATUS_ADMIN: Record<StatusAdmin, string> = {
  pending_provisioning: "Undangan diproses",
  pending_activation: "Menunggu aktivasi",
  active: "Aktif",
  inactive: "Nonaktif",
  invitation_cancelled: "Undangan dibatalkan",
};

/** Undangan yang belum diterima dapat dibatalkan Super Admin (US-208 TD-653); bukan untuk akun sendiri. */
export const bisaBatalkanUndangan = (a: AkunAdmin): boolean =>
  !a.is_self && (a.status === "pending_provisioning" || a.status === "pending_activation");

export interface AkunAdmin {
  readonly account_id: string;
  readonly email: string;
  readonly full_name: string;
  readonly status: StatusAdmin;
  readonly sub_roles: readonly KodeSubPeran[];
  /** Aplikasi Back Office yang boleh diakses (CR-063). */
  readonly apps: readonly KodeAplikasi[];
  readonly is_self: boolean;
}

/** NIK staf: 16 digit angka (US-201 AC8); nilainya tidak pernah ditampilkan ulang atau dicatat. */
export const NIK_STAF = /^[0-9]{16}$/;

export interface GalatForm {
  readonly subPeran?: string;
  readonly nik?: string;
}

/** Sub-peran sensitif (US-208 AC8, sama dengan `admin_domain::is_sensitive` di backend). */
export const SUB_PERAN_SENSITIF: readonly KodeSubPeran[] = ["super_admin", "auditor", "verifier", "finance", "privacy_officer"];

/**
 * Catatan pemberitahuan untuk sub-peran sensitif yang baru diberikan (US-208 AC8, US-1003 bagian admin): API
 * menjadwalkan email ke semua Super Admin dan Auditor aktif. `undefined` bila tidak ada sub-peran sensitif baru.
 */
export function catatanPemberitahuan(semula: readonly KodeSubPeran[], dipilih: readonly KodeSubPeran[]): string | undefined {
  const baru = SUB_PERAN_ADMIN.filter((s) => SUB_PERAN_SENSITIF.includes(s.kode) && dipilih.includes(s.kode) && !semula.includes(s.kode));
  if (baru.length === 0) return undefined;
  const daftar = baru.map((s) => s.label).join(", ");
  return `Pemberian sub-peran ${daftar} diberitahukan lewat email ke semua Super Admin dan Auditor aktif.`;
}

/** NIK staf wajib hanya saat Verifikator baru diberikan. */
export const perluNik = (semula: readonly KodeSubPeran[], dipilih: readonly KodeSubPeran[]): boolean =>
  dipilih.includes("verifier") && !semula.includes("verifier");

/**
 * Pemeriksaan sisi klien sebelum kirim (kemudahan; aturan sebenarnya ditegakkan API): minimal satu sub-peran,
 * Auditor tidak digabung sub-peran lain (US-208 AC6), dan NIK staf 16 digit hanya bila Verifikator baru diberikan.
 */
export function periksaPerubahan(
  semula: readonly KodeSubPeran[],
  dipilih: readonly KodeSubPeran[],
  nik: string,
): GalatForm {
  const g: { subPeran?: string; nik?: string } = {};
  if (dipilih.length === 0) {
    g.subPeran = "Pilih minimal satu sub-peran.";
  } else if (dipilih.includes("auditor") && dipilih.length > 1) {
    g.subPeran = "Pemisahan tugas: Auditor tidak dapat digabung dengan sub-peran lain.";
  } else if (semula.length === dipilih.length && dipilih.every((k) => semula.includes(k))) {
    g.subPeran = "Sub-peran sama dengan yang sudah dipegang.";
  }
  if (perluNik(semula, dipilih) && !NIK_STAF.test(nik)) {
    g.nik = "NIK staf harus 16 digit angka.";
  }
  return g;
}

/** Format email sederhana untuk umpan balik cepat; validasi sebenarnya di API (422 `invalid_format`). */
const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;

/** Galat per isian form tambah admin; `undefined` = isian itu tidak galat (dikosongkan saat pengguna mengetik). */
export interface GalatAkunBaru {
  readonly email?: string | undefined;
  readonly nama?: string | undefined;
  readonly subPeran?: string | undefined;
  readonly aplikasi?: string | undefined;
  readonly nik?: string | undefined;
}

/** Pemeriksaan sisi klien form tambah admin (US-208 AC1, AC6; US-201 AC8). Aturan sebenarnya ditegakkan API. */
export function periksaAkunBaru(
  email: string,
  nama: string,
  dipilih: readonly KodeSubPeran[],
  nik: string,
  aplikasi: readonly KodeAplikasi[],
): GalatAkunBaru {
  const g: { email?: string; nama?: string; subPeran?: string; aplikasi?: string; nik?: string } = {};
  if (!EMAIL.test(email.trim())) g.email = "Masukkan alamat email kerja yang valid.";
  if (nama.trim() === "") g.nama = "Nama lengkap wajib diisi.";
  if (dipilih.length === 0) {
    g.subPeran = "Pilih minimal satu sub-peran.";
  } else if (dipilih.includes("auditor") && dipilih.length > 1) {
    g.subPeran = "Pemisahan tugas: Auditor tidak dapat digabung dengan sub-peran lain.";
  }
  if (dipilih.includes("verifier") && !NIK_STAF.test(nik)) g.nik = "NIK staf harus 16 digit angka.";
  const galatAplikasi = periksaAplikasi(null, aplikasi);
  if (galatAplikasi !== undefined) g.aplikasi = galatAplikasi;
  return g;
}

/** Ada galat di form? */
export const adaGalat = (g: object): boolean => Object.values(g).some((v) => v !== undefined);
