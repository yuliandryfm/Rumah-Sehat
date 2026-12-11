import type { BackofficeComponents } from "@rs/api-client";
import { LABEL_STATUS_PERUSAHAAN, type StatusPerusahaan } from "../perusahaan/model.ts";

type S = BackofficeComponents["schemas"];

/**
 * Model layar "Daftar perusahaan" (US-1916 bagian K1, TD-39; wireframe C13 bagian 3): semua perusahaan dengan status
 * verifikasi, asal, dan jumlah anggota HR; panel anggota HR memakai daftar HR yang sama dengan penetapan Super Admin
 * (email tersamar, dibuka = dicatat E-05). Tanpa NPWP, alamat, telepon, ringkasan, atau hasil peserta (AC1).
 */
export type RingkasanPerusahaan = S["CorporateClientSummaryDto"];
export type DaftarHr = S["CorporateHrMembersDto"];
export type AnggotaHr = S["CorporateHrMemberDto"];
export type RiwayatStatus = S["CorporateStatusHistoryDto"];
export type ItemRiwayatStatus = S["CorporateStatusHistoryItemDto"];
export type HasilUbahStatus = S["CorporateStatusChangeDto"];

/** Batas alasan penonaktifan/pengaktifan kembali (kontrak `reason` `maxLength` 500). */
export const BATAS_ALASAN = 500;

/** "Dinonaktifkan" / "Diaktifkan kembali" untuk satu baris riwayat status. */
export const labelPerubahan = (i: Pick<ItemRiwayatStatus, "to_status">): string =>
  i.to_status === "inactive" ? "Dinonaktifkan" : "Diaktifkan kembali";

/** Pemeriksaan alasan di layar sebelum dikirim; validasi sebenarnya (1-500 karakter setelah dipangkas) tetap di API. */
export function periksaAlasan(teks: string): string | null {
  const a = teks.trim();
  if (a === "") return "Alasan wajib diisi. Tulis dasar keputusan secara singkat.";
  if (a.length > BATAS_ALASAN) return "Alasan paling banyak 500 karakter.";
  return null;
}

/** Saringan yang diterapkan: status kosong = semua status; teks kosong = tanpa pencarian. */
export interface Saringan {
  readonly status: StatusPerusahaan | "";
  readonly q: string;
}

export const SARINGAN_KOSONG: Saringan = { status: "", q: "" };

/** Batas teks pencarian (kontrak `q` `maxLength` 100). */
export const BATAS_CARI = 100;

/** Urutan pilihan status di saringan: urutan alur verifikasi. */
export const URUTAN_STATUS: readonly StatusPerusahaan[] = ["pending_verification", "active", "rejected", "inactive"];

export const labelStatus = (s: StatusPerusahaan): string => LABEL_STATUS_PERUSAHAAN[s];

/** Nada badge status (tidak hanya warna: badge selalu bertulisan, DG §5.6). */
export function nadaStatus(s: StatusPerusahaan): "success" | "info" | "danger" | "neutral" {
  switch (s) {
    case "active":
      return "success";
    case "pending_verification":
      return "info";
    case "rejected":
      return "danger";
    case "inactive":
      return "neutral";
  }
}

export const labelPeranHr = (a: Pick<AnggotaHr, "role">): string => (a.role === "super_admin" ? "Super Admin HR" : "HR");

export const labelAkunHr = (a: Pick<AnggotaHr, "account_active">): string => (a.account_active ? "Aktif" : "Belum aktif atau nonaktif");

/** "2 HR", "Belum ada HR". */
export const labelJumlahHr = (n: number): string => (n === 0 ? "Belum ada HR" : `${String(n)} HR`);

/** Teks hasil kosong menurut saringan yang diterapkan. */
export function teksKosong(s: Saringan): { judul: string; isi: string } {
  if (s.status === "" && s.q === "") {
    return { judul: "Belum ada perusahaan", isi: "Perusahaan muncul di sini setelah mendaftar sendiri atau dibuatkan Verifikator." };
  }
  return { judul: "Tidak ada perusahaan yang cocok", isi: "Ubah status atau teks pencarian, atau pilih Atur ulang untuk melihat semua perusahaan." };
}
