/**
 * Model formulir publik pemulihan akses HR `/bantuan-akses` (A32-T15 bagian P3; ADR-032 butir 7.3 Pengajuan;
 * rancangan A32-T15 §3.1). Validasi di sini hanya bantuan: server (`POST /v1/public/corporate-access-recovery-requests`)
 * tetap sumber kebenaran. Isian hanya di memori halaman: tidak disimpan di perangkat. **Tanpa** isian kode,
 * password, kode pemulihan, atau nomor WhatsApp baru (ADR-032 butir 7.3: "tanpa kolom kode atau password";
 * "Isian tidak memuat nomor baru").
 */

export type KodeAlasan = "lost_number" | "changed_number" | "other";

export interface IsianBantuan {
  email: string;
  requester_name: string;
  reason_code: KodeAlasan | "";
  note: string;
}

export type NamaIsianBantuan = keyof IsianBantuan;
export type GalatBantuan = Partial<Record<NamaIsianBantuan, string>>;

export const ISIAN_BANTUAN_KOSONG: IsianBantuan = { email: "", requester_name: "", reason_code: "", note: "" };

/** Urutan tampil isian (dipakai untuk fokus ke galat pertama, DG §5.3). */
export const URUTAN_ISIAN: readonly NamaIsianBantuan[] = ["email", "requester_name", "reason_code", "note"];

/**
 * Label alasan. Sumber: ADR-032 butir 7.3 "nomor hilang, ganti nomor, lainnya" dan deskripsi kontrak
 * `AccessRecoveryRequest.reason_code` di `openapi/public.json` (rancangan §3.1).
 */
export const ALASAN: readonly { readonly kode: KodeAlasan; readonly label: string }[] = [
  { kode: "lost_number", label: "Nomor WhatsApp hilang" },
  { kode: "changed_number", label: "Ganti nomor WhatsApp" },
  { kode: "other", label: "Lainnya" },
];

export const LABEL_BANTUAN: Record<NamaIsianBantuan, string> = {
  email: "Email akun HR",
  requester_name: "Nama lengkap",
  reason_code: "Alasan",
  note: "Keterangan (opsional)",
};

/** Batas dari kontrak `AccessRecoveryRequest` (openapi/public.json): email 5–254, nama 1–120, keterangan ≤ 500. */
export const BATAS_BANTUAN = { emailMin: 5, email: 254, requester_name: 120, note: 500 } as const;

/** Jumlah karakter seperti server (`chars().count()` Rust = titik kode Unicode), bukan unit UTF-16. */
export function panjangKarakter(teks: string): number {
  // Pasangan surrogate UTF-16 dihitung satu karakter (satu titik kode).
  return teks.replace(/[\uD800-\uDBFF][\uDC00-\uDFFF]/g, "_").length;
}

/** Galat isian; objek kosong = boleh dikirim. */
export function periksaBantuan(isian: IsianBantuan): GalatBantuan {
  const galat: GalatBantuan = {};
  const email = isian.email.trim();
  if (email === "") galat.email = "Email akun HR wajib diisi.";
  else if (panjangKarakter(email) > BATAS_BANTUAN.email) galat.email = "Email akun HR paling banyak 254 karakter.";
  else if (panjangKarakter(email) < BATAS_BANTUAN.emailMin || !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email)) {
    galat.email = "Format email tidak sesuai. Contoh: nama@perusahaan.co.id.";
  }
  const nama = isian.requester_name.trim();
  if (nama === "") galat.requester_name = "Nama lengkap wajib diisi.";
  else if (panjangKarakter(nama) > BATAS_BANTUAN.requester_name) galat.requester_name = "Nama lengkap paling banyak 120 karakter.";
  if (isian.reason_code === "") galat.reason_code = "Pilih alasan.";
  if (panjangKarakter(isian.note.trim()) > BATAS_BANTUAN.note) galat.note = "Keterangan paling banyak 500 karakter.";
  return galat;
}

/** Badan permintaan: tepat empat kunci kontrak (`deny_unknown_fields`), nilai di-trim, keterangan kosong = `null`. */
export function badanBantuan(isian: IsianBantuan): {
  email: string;
  requester_name: string;
  reason_code: string;
  note: string | null;
} {
  const note = isian.note.trim();
  return {
    email: isian.email.trim(),
    requester_name: isian.requester_name.trim(),
    reason_code: isian.reason_code,
    note: note === "" ? null : note,
  };
}
