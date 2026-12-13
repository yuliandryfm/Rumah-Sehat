import type { BackofficeComponents } from "@rs/api-client";

type S = BackofficeComponents["schemas"];

/**
 * Bentuk respons antrean dan keputusan verifikasi perusahaan (F1-T104, `corporate/dto.rs`).
 * Dua DTO ini ditulis lokal karena `openapi/backoffice.json` memberi nama skema yang sama
 * (`QueueItemDto`, `DecisionDto`, `QueueEnvelope`, `DecisionEnvelope`) dengan modul verifikasi identitas, sehingga
 * tipe hasil generator untuk endpoint perusahaan menunjuk ke bentuk identitas (cacat spesifikasi, dilaporkan).
 * Skema yang tidak bentrok (`DetailDto`, `DocumentUrlDto`, `DocumentKindDto`, `CorporateStatusDto`) tetap dari generator.
 */
export type OriginPerusahaan = S["OriginDto"];
export type StatusPerusahaan = S["CorporateStatusDto"];
export type JenisDokumen = S["DocumentKindDto"];
export type DetailPerusahaan = S["DetailDto"];
export type DokumenUrl = S["DocumentUrlDto"];
export type AlasanTolakPerusahaan = S["RejectionReasonDto"];
export type PermintaanBuatPerusahaan = S["CorporateClientCreateRequest"];
export type PerusahaanDibuat = S["CorporateClientCreatedDto"];

export interface ItemAntreanPerusahaan {
  readonly corporate_client_id: string;
  readonly legal_name: string;
  readonly nib: string;
  readonly origin: OriginPerusahaan;
  readonly submission_round: number;
  readonly submitted_at: string;
  /** NIB yang sama dipakai perusahaan lain yang belum terhapus, status apa pun (CR-035). */
  readonly nib_used_by_other_company?: boolean;
}

/** Teks penanda CR-035 di antrean dan detail (tanpa nama atau data perusahaan lain). */
export const TEKS_NIB_DIPAKAI = "NIB sudah dipakai perusahaan lain";

export interface KeputusanPerusahaan {
  readonly corporate_client_id: string;
  readonly status: StatusPerusahaan;
  readonly submission_round: number;
  readonly rejection_reason?: string | null;
}

export const LABEL_DOKUMEN_PERUSAHAAN: Record<JenisDokumen, string> = {
  nib: "Dokumen NIB",
  npwp: "Dokumen NPWP",
  authority_proof: "Bukti kewenangan pendaftar",
};

export const LABEL_STATUS_PERUSAHAAN: Record<StatusPerusahaan, string> = {
  pending_verification: "Menunggu verifikasi",
  active: "Aktif",
  rejected: "Ditolak",
  inactive: "Nonaktif",
};

export const LABEL_ORIGIN: Record<OriginPerusahaan, string> = {
  self_registered: "Mendaftar sendiri",
  created_by_admin: "Dibuat admin",
};

/** Kolom "Sumber" wireframe C13: putaran > 1 berarti pengajuan ulang setelah ditolak. */
export function sumber(item: Pick<ItemAntreanPerusahaan, "origin" | "submission_round">): string {
  return item.submission_round > 1 ? "Pengajuan ulang" : LABEL_ORIGIN[item.origin];
}

/** Field data perusahaan yang dapat dikoreksi HR (CR-036) dan satu penanda koreksi (CR-040). */
export type FieldKoreksi = S["CorrectableFieldDto"];
export type FieldDikoreksi = S["CorrectedFieldDto"];

/** Teks penanda CR-040 (keputusan user Q34 = A): pendek, di samping field yang berubah. */
export const TEKS_DATA_DIKOREKSI = "Data dikoreksi";

export const LABEL_FIELD_KOREKSI: Record<FieldKoreksi, string> = {
  legal_name: "Nama badan usaha",
  nib: "NIB",
  npwp: "NPWP",
  office_address: "Alamat kantor",
  office_phone: "Telepon kantor",
};

/**
 * Nilai putaran sebelumnya untuk `field` bila field itu dikoreksi HR pada putaran berjalan (CR-040); `undefined`
 * bila tidak berubah. NIB/NPWP sebelumnya sudah termasking dari server (nilai lengkap tidak disimpan).
 */
export function nilaiSebelumnya(detail: Pick<DetailPerusahaan, "corrected_fields">, field: FieldKoreksi): string | undefined {
  return detail.corrected_fields.find((f) => f.field === field)?.previous_value;
}

/** NIB di daftar: hanya empat digit terakhir (wireframe C13 `************1234`); lengkap hanya di panel detail. */
export function nibTermasking(nib: string): string {
  return `************${nib.slice(-4)}`;
}

/** Batas panjang isian sesuai kontrak `CorporateClientCreateRequest` (`openapi/backoffice.json`). */
export const BATAS_FORM = { legal_name: 200, nib: 13, npwp: 16, office_address: 500, office_phone: 32, hr_email: 254 } as const;

/** Isian teks formulir "Buat perusahaan" (dokumen dikirim terpisah sebagai berkas, lalu ID slot unggahnya). */
export type IsianBuatPerusahaan = Omit<PermintaanBuatPerusahaan, "documents">;
export type KolomForm = keyof IsianBuatPerusahaan;

/** Berkas dokumen perusahaan yang dipilih Verifikator (US-1903 AC1, TD-633): ketiganya wajib. */
export type BerkasPerusahaan = Record<JenisDokumen, File | null>;

/** Urutan dan label berkas di formulir "Buat perusahaan". */
export const DOKUMEN_BUAT: readonly { readonly jenis: JenisDokumen; readonly label: string; readonly hint: string }[] = [
  { jenis: "nib", label: "Dokumen NIB", hint: "Pindaian atau foto NIB perusahaan." },
  { jenis: "npwp", label: "Dokumen NPWP", hint: "Pindaian atau foto NPWP badan." },
  {
    jenis: "authority_proof",
    label: "Bukti kewenangan HR pertama",
    hint: "Surat kuasa atau surat penugasan dari direksi yang bertanda tangan.",
  },
];

/** Jenis berkas yang diterima (NFR-SEC-08): sama dengan unggahan dokumen perusahaan lainnya. */
export const TERIMA_BERKAS = ".jpg,.jpeg,.png,.pdf,image/jpeg,image/png,application/pdf";
const JENIS_BERKAS = ["image/jpeg", "image/png", "application/pdf"];
const BATAS_FOTO = 5_242_880;
const BATAS_PDF = 10_485_760;

/** Pemeriksaan bantuan satu berkas (server tetap memeriksa isi). `null` = boleh diunggah. */
export function periksaBerkas(label: string, f: File | null): string | null {
  if (f === null) return `${label} wajib dilampirkan.`;
  if (!JENIS_BERKAS.includes(f.type)) return "Jenis berkas tidak didukung. Unggah JPG, PNG, atau PDF.";
  if (f.size <= 0) return "Berkas kosong. Pilih berkas lain.";
  if (f.type === "application/pdf" ? f.size > BATAS_PDF : f.size > BATAS_FOTO) {
    return "Ukuran berkas melebihi batas. Foto JPG atau PNG paling besar 5 MiB, PDF paling besar 10 MiB.";
  }
  return null;
}

/** Galat bantuan per berkas (kunci = jenis dokumen). */
export function validasiBerkas(b: BerkasPerusahaan): Partial<Record<JenisDokumen, string>> {
  const e: Partial<Record<JenisDokumen, string>> = {};
  for (const d of DOKUMEN_BUAT) {
    const g = periksaBerkas(d.label, b[d.jenis]);
    if (g !== null) e[d.jenis] = g;
  }
  return e;
}

/**
 * Validasi bantuan di klien (server tetap penentu, 422). NIB tepat 13 angka dan NPWP badan tepat 16 angka
 * (KEPUTUSAN-325, sama dengan pendaftaran mandiri); email hanya bentuk dasar.
 */
export function validasiForm(f: IsianBuatPerusahaan): Partial<Record<KolomForm, string>> {
  const e: Partial<Record<KolomForm, string>> = {};
  const wajib: Record<KolomForm, string> = {
    legal_name: "Nama badan usaha",
    nib: "NIB",
    npwp: "NPWP",
    office_address: "Alamat kantor",
    office_phone: "Telepon kantor",
    hr_email: "Email HR pertama",
  };
  for (const k of Object.keys(wajib) as KolomForm[]) {
    const v = f[k].trim();
    if (v === "") e[k] = `${wajib[k]} wajib diisi.`;
    else if (k !== "nib" && k !== "npwp" && v.length > BATAS_FORM[k]) e[k] = `${wajib[k]} maksimal ${String(BATAS_FORM[k])} karakter.`;
  }
  if (e.nib === undefined && !/^[0-9]{13}$/.test(f.nib.trim())) e.nib = "NIB harus tepat 13 angka.";
  if (e.npwp === undefined && !/^[0-9]{16}$/.test(f.npwp.trim())) {
    e.npwp = "NPWP harus tepat 16 angka (NPWP 15 angka lama: tambahkan angka 0 di depan).";
  }
  if (e.hr_email === undefined && !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(f.hr_email.trim())) {
    e.hr_email = "Masukkan email yang valid, misalnya nama@perusahaan.example.";
  }
  return e;
}
