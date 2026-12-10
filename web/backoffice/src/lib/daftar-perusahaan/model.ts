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
