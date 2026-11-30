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

export type StatusAdmin = "pending_activation" | "active" | "inactive";

export const LABEL_STATUS_ADMIN: Record<StatusAdmin, string> = {
  pending_activation: "Menunggu aktivasi",
  active: "Aktif",
  inactive: "Nonaktif",
};

export interface AkunAdmin {
  readonly account_id: string;
  readonly email: string;
  readonly full_name: string;
  readonly status: StatusAdmin;
  readonly sub_roles: readonly KodeSubPeran[];
  readonly is_self: boolean;
}

/** NIK staf: 16 digit angka (US-201 AC8); nilainya tidak pernah ditampilkan ulang atau dicatat. */
export const NIK_STAF = /^[0-9]{16}$/;

export interface GalatForm {
  readonly subPeran?: string;
  readonly nik?: string;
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
