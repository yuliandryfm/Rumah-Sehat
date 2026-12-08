import type { BadgeTone } from "@rs/ui";
import { LABEL_STATUS, labelDokumen } from "../verifikasi/model.ts";
import type { AsalPendaftaran, DokumenProfil, ProfilPerusahaan } from "./klien.ts";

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
