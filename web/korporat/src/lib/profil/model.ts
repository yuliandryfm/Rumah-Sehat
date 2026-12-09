import type { BadgeTone } from "@rs/ui";
import { LABEL_STATUS, labelDokumen } from "../verifikasi/model.ts";
import type { AsalPendaftaran, DokumenProfil, PengajuanDataLegal, ProfilPerusahaan } from "./klien.ts";

/**
 * Model tampilan halaman Profil perusahaan (CR-054 paket 1, hanya baca). Semua isi turunan dari
 * `GET /v1/corporate/company-profile`; tidak ada data yang dikarang. Nilai yang tidak dikenal (status atau asal baru
 * dari server) tampil netral, bukan ditebak.
 */

export function labelStatusPerusahaan(status: string): { readonly label: string; readonly tone: BadgeTone } {
  if (status === "active" || status === "pending_verification" || status === "rejected") return LABEL_STATUS[status];
  return { label: "Status belum diketahui", tone: "neutral" };
}

const LABEL_ASAL: Record<AsalPendaftaran, string> = {
  self_registered: "Didaftarkan sendiri oleh HR perusahaan",
  created_by_admin: "Didaftarkan oleh tim Ruang Sehat",
};

export function labelAsal(asal: string): string {
  return (LABEL_ASAL as Record<string, string | undefined>)[asal] ?? "Tidak diketahui";
}

/** NPWP tersamar dari server (`************1234`) ditampilkan dengan titik tengah agar mudah dibaca: `•••• 1234`. */
export function tampilNpwpTersamar(nilai: string): string {
  const m = /^\*+(.{1,4})$/.exec(nilai);
  return m?.[1] === undefined ? nilai : `•••• ${m[1]}`;
}

/** Banyaknya dokumen verifikasi yang tersimpan. */
export function hitungDokumenTersimpan(docs: readonly DokumenProfil[]): number {
  return docs.filter((d) => d.uploaded_at !== null && d.uploaded_at !== undefined).length;
}

export const labelJenisDokumen = (d: DokumenProfil): string => labelDokumen(d.kind);

/** Perusahaan belum Aktif: profil tetap terbaca, tindak lanjut ada di halaman Status verifikasi. */
export const belumAktif = (p: ProfilPerusahaan): boolean => p.status !== "active";

/** Teks "Aktif sejak" tanpa tanggal: belum Aktif, atau Aktif tetapi waktunya tidak tercatat (tidak ditebak). */
export const teksAktifKosong = (p: ProfilPerusahaan): string => (belumAktif(p) ? "Belum aktif" : "Tidak tercatat");

/**
 * Pengajuan perubahan nama badan usaha, NIB, dan NPWP (CR-054 paket 2 Bagian B, jawaban pemilik Q4): status dan daftar
 * perubahan dari `legal_change_request` di profil. NPWP baru selalu tersamar dari server.
 */
export function labelStatusPengajuan(status: string): { readonly label: string; readonly tone: BadgeTone } {
  if (status === "pending") return { label: "Sedang diperiksa", tone: "info" };
  if (status === "approved") return { label: "Disetujui", tone: "success" };
  if (status === "rejected") return { label: "Ditolak", tone: "danger" };
  return { label: "Status belum diketahui", tone: "neutral" };
}

/** Daftar perubahan yang diajukan, urut nama, NIB, NPWP; hanya field yang diajukan. */
export function daftarPerubahan(
  p: Pick<PengajuanDataLegal, "new_legal_name" | "new_nib" | "new_npwp_masked">,
): readonly { readonly label: string; readonly nilai: string; readonly angka: boolean }[] {
  const out: { label: string; nilai: string; angka: boolean }[] = [];
  if (p.new_legal_name !== null && p.new_legal_name !== undefined) out.push({ label: "Nama badan usaha", nilai: p.new_legal_name, angka: false });
  if (p.new_nib !== null && p.new_nib !== undefined) out.push({ label: "NIB", nilai: p.new_nib, angka: true });
  if (p.new_npwp_masked !== null && p.new_npwp_masked !== undefined) {
    out.push({ label: "NPWP", nilai: tampilNpwpTersamar(p.new_npwp_masked), angka: true });
  }
  return out;
}

/** Pengajuan masih menunggu keputusan: Super Admin tidak dapat mengajukan lagi. */
export const pengajuanTerbuka = (p: ProfilPerusahaan): boolean => p.legal_change_request?.status === "pending";

/** NPWP yang diketik dengan pemisah umum (spasi, titik, strip) dirapikan menjadi angka saja. */
export const rapikanNpwp = (nilai: string): string => nilai.replace(/[\s.-]/g, "");

/** Pemeriksaan isian pengajuan di klien (server tetap memeriksa); kunci = nama field kontrak. */
export function periksaPengajuan(isi: {
  readonly nama: string;
  readonly nib: string;
  readonly npwp: string;
  readonly jumlahDokumen: number;
}): Record<string, string> {
  const g: Record<string, string> = {};
  const nama = isi.nama.trim();
  if (nama === "") g["legal_name"] = "Nama badan usaha wajib diisi.";
  else if (nama.length > 200) g["legal_name"] = "Maksimal 200 karakter.";
  if (!/^[0-9]{13}$/.test(isi.nib.trim())) g["nib"] = "NIB terdiri dari 13 angka.";
  const npwp = rapikanNpwp(isi.npwp);
  if (npwp !== "" && !/^[0-9]{16}$/.test(npwp)) g["npwp"] = "NPWP baru terdiri dari 16 angka. Kosongkan bila tidak berubah.";
  if (isi.jumlahDokumen === 0) g["documents"] = "Lampirkan minimal satu dokumen pendukung.";
  return g;
}
