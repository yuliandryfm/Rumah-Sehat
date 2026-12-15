import type { BadgeTone } from "@rs/ui";

/** Status verifikasi tenaga kesehatan (DD A4.1). */
export type StatusNakes = "pending" | "approved" | "rejected";
/** Profesi (US-202 AC1). */
export type Profesi = "doctor" | "psychologist" | "physiotherapist" | "medical_staff";

const STATUS: Readonly<Record<StatusNakes, { readonly label: string; readonly tone: BadgeTone }>> = {
  pending: { label: "Menunggu verifikasi", tone: "warning" },
  approved: { label: "Disetujui", tone: "success" },
  rejected: { label: "Ditolak", tone: "danger" },
};

export function statusNakes(v: string): { readonly label: string; readonly tone: BadgeTone } {
  return (STATUS as Record<string, { readonly label: string; readonly tone: BadgeTone }>)[v] ?? { label: v, tone: "neutral" };
}

export const FILTER_STATUS: readonly { readonly nilai: StatusNakes; readonly label: string }[] = [
  { nilai: "pending", label: "Menunggu verifikasi" },
  { nilai: "approved", label: "Disetujui" },
  { nilai: "rejected", label: "Ditolak" },
];

export const PROFESI: readonly { readonly nilai: Profesi; readonly label: string }[] = [
  { nilai: "doctor", label: "Dokter" },
  { nilai: "psychologist", label: "Psikolog" },
  { nilai: "physiotherapist", label: "Fisioterapis" },
  { nilai: "medical_staff", label: "Tenaga medis" },
];

export function labelProfesi(v: string): string {
  return PROFESI.find((p) => p.nilai === v)?.label ?? v;
}

const DOKUMEN: Readonly<Record<string, string>> = {
  str: "STR",
  sip: "SIP",
  assignment_letter: "Dokumen penugasan dari klinik",
};

export function labelDokumen(v: string): string {
  return DOKUMEN[v] ?? v;
}

const PERIKSA: Readonly<Record<string, { readonly label: string; readonly tone: BadgeTone }>> = {
  pending: { label: "Menunggu pemeriksaan", tone: "warning" },
  approved: { label: "Disetujui", tone: "success" },
  rejected: { label: "Ditolak", tone: "danger" },
};

export function statusDokumenNakes(v: string): { readonly label: string; readonly tone: BadgeTone } {
  return PERIKSA[v] ?? { label: v, tone: "neutral" };
}

/** Batas isian konfirmasi afiliasi, sama dengan server (CHECK `ck_hw_affil_conf_*`). */
export const BATAS_AFILIASI = { confirmation_method: 200, clinic_officer_name: 100 } as const;

export interface IsianAfiliasi {
  readonly confirmed_on: string;
  readonly confirmation_method: string;
  readonly clinic_officer_name: string;
}

export type GalatAfiliasi = Partial<Record<keyof IsianAfiliasi, string>>;

/** Pemeriksaan di layar (server tetap memeriksa ulang): tanggal wajib dan tidak setelah hari ini (WIB). */
export function validasiAfiliasi(i: IsianAfiliasi, hariIni: string): GalatAfiliasi {
  const g: { -readonly [K in keyof IsianAfiliasi]?: string } = {};
  if (!/^\d{4}-\d{2}-\d{2}$/.test(i.confirmed_on)) g.confirmed_on = "Isi tanggal konfirmasi.";
  else if (i.confirmed_on > hariIni) g.confirmed_on = "Tanggal konfirmasi tidak boleh setelah hari ini.";
  if (i.confirmation_method.trim() === "") g.confirmation_method = "Isi cara konfirmasi.";
  if (i.clinic_officer_name.trim() === "") g.clinic_officer_name = "Isi nama petugas klinik.";
  return g;
}
