import type { BackofficeComponents } from "@rs/api-client";

type S = BackofficeComponents["schemas"];

/**
 * Model layar "Perubahan data perusahaan" (CR-054 paket 2 Bagian B; jawaban pemilik Q3 KEPUTUSAN-1599, Q4
 * KEPUTUSAN-1600): pengajuan perubahan nama badan usaha, NIB, dan NPWP dari Super Admin HR, serta penetapan Super Admin HR
 * oleh Verifikator bila Super Admin terakhir tidak dapat dihubungi. Semua isi turunan dari `openapi/backoffice.json`.
 */
export type ItemAntreanPerubahan = S["LegalChangeQueueItemDto"];
export type DetailPerubahan = S["LegalChangeDetailDto"];
export type KeputusanPerubahan = S["LegalChangeDecisionDto"];
export type FieldLegal = S["CorporateLegalFieldDto"];
export type PerusahaanRingkas = S["CorporateClientRefDto"];
export type DaftarHr = S["CorporateHrMembersDto"];
export type AnggotaHr = S["CorporateHrMemberDto"];
export type AlasanPenetapan = S["SuperAdminAssignmentReasonDto"];
export type HasilPenetapan = S["SuperAdminAssignmentDto"];
export type SlotUnggah = S["CorporateUploadSlotDto"];

export const LABEL_FIELD_LEGAL: Record<FieldLegal, string> = {
  legal_name: "Nama badan usaha",
  nib: "NIB",
  npwp: "NPWP",
};

/** Ringkasan field yang diajukan berubah, urut nama, NIB, NPWP ("Nama badan usaha, NPWP"). */
export const ringkasField = (f: readonly FieldLegal[]): string => f.map((x) => LABEL_FIELD_LEGAL[x]).join(", ");

export const LABEL_STATUS_PENGAJUAN: Record<DetailPerubahan["status"], string> = {
  pending: "Menunggu pemeriksaan",
  approved: "Disetujui",
  rejected: "Ditolak",
};

/**
 * Alasan penetapan Super Admin HR (daftar tertutup kontrak). `super_admin_unreachable` dari jawaban pemilik Q3; dua
 * lainnya usulan yang menunggu konfirmasi pemilik (dilaporkan sebagai pertanyaan bisnis).
 */
export const LABEL_ALASAN_PENETAPAN: Record<AlasanPenetapan, string> = {
  super_admin_unreachable: "Super Admin HR terakhir tidak dapat dihubungi",
  super_admin_left_company: "Super Admin HR sudah tidak bekerja di perusahaan",
  no_active_super_admin: "Perusahaan tidak punya Super Admin HR aktif",
};

export const ALASAN_PENETAPAN: readonly AlasanPenetapan[] = [
  "super_admin_unreachable",
  "super_admin_left_company",
  "no_active_super_admin",
];

/** NIB tepat 13 angka (kontrak `GET /backoffice/v1/corporate-clients?nib=`). */
export const nibSah = (nib: string): boolean => /^[0-9]{13}$/.test(nib.trim());

/** HR yang dapat ditetapkan: peran HR biasa dengan akun aktif. */
export const bisaDitetapkan = (a: AnggotaHr): boolean => a.role === "hr" && a.account_active;
