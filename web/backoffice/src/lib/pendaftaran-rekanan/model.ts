/**
 * Label dan validasi tampilan pendaftaran rekanan (US-205 AC1). Validasi di sini hanya kemudahan: aturan yang mengikat
 * (panjang, zona waktu, dokumen, berkas) tetap diperiksa API Rust, dan galat per isian dari server ditampilkan apa adanya.
 */
import type { BadgeTone } from "@rs/ui";

export type JenisRekanan = "clinic" | "lab" | "beauty_store" | "medical_device_store" | "pharmacy";
export type SumberSistem = "own_system" | "rme_minimal";
export type StatusRekanan = "pending_verification" | "active" | "inactive" | "rejected";
export type StatusIntegrasi = "not_started" | "testing" | "active" | "disrupted" | "inactive";
export type StatusDokumen = "pending" | "approved" | "rejected" | "superseded";

/** Jenis rekanan (US-205 AC1) beserta keterangan singkat untuk kartu pilihan. */
export const JENIS_REKANAN: readonly { readonly nilai: JenisRekanan; readonly label: string; readonly ket: string }[] = [
  { nilai: "clinic", label: "Klinik", ket: "Pendaftaran klinik, home visit, dan tenaga kesehatan. Dapat sekaligus outlet." },
  { nilai: "lab", label: "Laboratorium", ket: "Pendaftaran pemeriksaan lab." },
  { nilai: "pharmacy", label: "Apotek", ket: "Outlet obat bebas dan produk kesehatan." },
  { nilai: "beauty_store", label: "Toko kecantikan", ket: "Outlet produk kecantikan. Tidak menjual obat bebas." },
  { nilai: "medical_device_store", label: "Toko alat kesehatan", ket: "Outlet alat kesehatan. Tidak menjual obat bebas." },
];

export function labelJenis(v: string): string {
  return JENIS_REKANAN.find((j) => j.nilai === v)?.label ?? v;
}

/** Zona waktu usaha: nama IANA WIB, WITA, WIT (sama dengan daftar server). */
export const ZONA_WAKTU: readonly { readonly nilai: string; readonly label: string; readonly ket: string }[] = [
  { nilai: "Asia/Jakarta", label: "WIB", ket: "Asia/Jakarta" },
  { nilai: "Asia/Makassar", label: "WITA", ket: "Asia/Makassar" },
  { nilai: "Asia/Jayapura", label: "WIT", ket: "Asia/Jayapura" },
];

export function labelZona(v: string): string {
  const z = ZONA_WAKTU.find((x) => x.nilai === v);
  return z === undefined ? v : `${z.label} (${z.ket})`;
}

export const SUMBER_SISTEM: readonly { readonly nilai: SumberSistem; readonly label: string; readonly ket: string }[] = [
  { nilai: "own_system", label: "Sistem sendiri", ket: "Data rekanan dikirim dari sistem milik rekanan lewat integrasi." },
  { nilai: "rme_minimal", label: "RME minimalis", ket: "Rekanan memakai RME minimalis Ruang Sehat." },
];

export function labelSumber(v: string): string {
  return SUMBER_SISTEM.find((s) => s.nilai === v)?.label ?? v;
}

const STATUS: Readonly<Record<StatusRekanan, { readonly label: string; readonly tone: BadgeTone }>> = {
  pending_verification: { label: "Menunggu verifikasi", tone: "warning" },
  active: { label: "Aktif", tone: "success" },
  inactive: { label: "Nonaktif", tone: "neutral" },
  rejected: { label: "Ditolak", tone: "danger" },
};

export function statusRekanan(v: string): { readonly label: string; readonly tone: BadgeTone } {
  return (STATUS as Record<string, { readonly label: string; readonly tone: BadgeTone }>)[v] ?? { label: v, tone: "neutral" };
}

const INTEGRASI: Readonly<Record<StatusIntegrasi, string>> = {
  not_started: "Belum dimulai",
  testing: "Uji coba",
  active: "Aktif",
  disrupted: "Terganggu",
  inactive: "Nonaktif",
};

export function labelIntegrasi(v: string): string {
  return (INTEGRASI as Record<string, string>)[v] ?? v;
}

const DOKUMEN: Readonly<Record<StatusDokumen, { readonly label: string; readonly tone: BadgeTone }>> = {
  pending: { label: "Menunggu pemeriksaan", tone: "warning" },
  approved: { label: "Disetujui", tone: "success" },
  rejected: { label: "Ditolak", tone: "danger" },
  superseded: { label: "Digantikan", tone: "neutral" },
};

export function statusDokumen(v: string): { readonly label: string; readonly tone: BadgeTone } {
  return (DOKUMEN as Record<string, { readonly label: string; readonly tone: BadgeTone }>)[v] ?? { label: v, tone: "neutral" };
}

/** Batas panjang isian, sama dengan server (CHECK `ck_partner_*`). */
export const BATAS = {
  legal_name: 200,
  display_name: 200,
  address_line: 500,
  province_name: 100,
  city_name: 100,
  postal_code: 16,
  document_number: 100,
  delete_reason: 500,
  decision_reason: 500,
} as const;

/** Tanggal hari ini menurut WIB (YYYY-MM-DD), sama dengan aturan server untuk dokumen kedaluwarsa. */
export function hariIniWib(sekarang: Date = new Date()): string {
  return new Intl.DateTimeFormat("en-CA", { timeZone: "Asia/Jakarta", year: "numeric", month: "2-digit", day: "2-digit" }).format(sekarang);
}

/** Dokumen yang tanggal berakhirnya sebelum hari ini (WIB) tidak dapat disetujui (US-205 AC2). */
export function dokumenKedaluwarsa(berakhir: string | null | undefined, hariIni: string): boolean {
  return berakhir !== null && berakhir !== undefined && /^\d{4}-\d{2}-\d{2}$/.test(berakhir) && berakhir < hariIni;
}

/** Dokumen izin per pendaftaran (angka teknis server). */
export const MAKS_DOKUMEN = 5;
export const JENIS_BERKAS = "application/pdf,image/jpeg,image/png";

export type KolomTeks = "legal_name" | "display_name" | "address_line" | "province_name" | "city_name" | "postal_code";

export interface IsianDokumen {
  readonly kunci: string;
  readonly berkas: File | null;
  readonly nomor: string;
  readonly terbit: string;
  readonly berakhir: string;
}

export interface IsianPendaftaran {
  readonly legal_name: string;
  readonly display_name: string;
  readonly partner_type: JenisRekanan | "";
  readonly also_outlet: boolean;
  readonly address_line: string;
  readonly province_name: string;
  readonly city_name: string;
  readonly postal_code: string;
  readonly time_zone: string;
  readonly system_source: SumberSistem | "";
  readonly dokumen: readonly IsianDokumen[];
}

/** Galat per isian; kunci dokumen memakai pola server `license_documents[i].<isian>`. */
export type GalatIsianForm = Readonly<Record<string, string>>;

const WAJIB: readonly [KolomTeks, string][] = [
  ["legal_name", "Nama badan usaha"],
  ["display_name", "Nama tampil"],
  ["address_line", "Alamat"],
  ["province_name", "Provinsi"],
  ["city_name", "Kota/kabupaten"],
];

/** Pemeriksaan sebelum mengirim; kosong = boleh dikirim. */
export function validasiPendaftaran(i: IsianPendaftaran): GalatIsianForm {
  const g: Record<string, string> = {};
  for (const [k, label] of WAJIB) {
    const v = i[k].trim();
    if (v === "") g[k] = `${label} wajib diisi`;
    else if (v.length > BATAS[k]) g[k] = `${label} paling banyak ${String(BATAS[k])} karakter`;
  }
  if (i.postal_code.trim() !== "" && !/^[0-9]{1,16}$/.test(i.postal_code.trim())) g["postal_code"] = "Kode pos hanya angka";
  if (i.partner_type === "") g["partner_type"] = "Pilih jenis rekanan";
  if (!ZONA_WAKTU.some((z) => z.nilai === i.time_zone)) g["time_zone"] = "Pilih zona waktu";
  if (i.system_source === "") g["system_source"] = "Pilih sumber sistem";
  if (i.dokumen.length === 0) g["license_documents"] = "Lampirkan minimal satu dokumen izin usaha";
  i.dokumen.forEach((d, n) => {
    if (d.berkas === null) g[`license_documents[${String(n)}].upload_slot_id`] = "Pilih berkas dokumen";
    if (d.terbit !== "" && d.berakhir !== "" && d.berakhir < d.terbit) {
      g[`license_documents[${String(n)}].expires_on`] = "Tanggal berakhir tidak boleh sebelum tanggal terbit";
    }
  });
  return g;
}

/** Tanggal `YYYY-MM-DD` → "2 Jan 2026" (tanggal kalender, tanpa zona). */
export function formatTanggal(v: string | null | undefined): string {
  if (v === null || v === undefined || !/^\d{4}-\d{2}-\d{2}$/.test(v)) return "-";
  const [y, m, d] = v.split("-").map(Number) as [number, number, number];
  return new Intl.DateTimeFormat("id-ID", { day: "numeric", month: "short", year: "numeric", timeZone: "UTC" }).format(new Date(Date.UTC(y, m - 1, d)));
}
