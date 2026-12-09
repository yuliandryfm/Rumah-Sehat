import type { BadgeTone } from "@rs/ui";
import type { AnggotaHr, PeranHr, StatusHr } from "./klien.ts";

/** Label dan nada status akun HR (wireframe K01 layar 10). */
export const LABEL_STATUS: Record<StatusHr, { readonly label: string; readonly tone: BadgeTone }> = {
  active: { label: "Aktif", tone: "success" },
  pending_activation: { label: "Menunggu aktivasi", tone: "warning" },
  invitation_processing: { label: "Undangan diproses", tone: "warning" },
  inactive: { label: "Nonaktif", tone: "neutral" },
};

/** Label peran HR (CR-054 P2). */
export const LABEL_PERAN: Record<PeranHr, { readonly label: string; readonly tone: BadgeTone }> = {
  super_admin: { label: "Super Admin HR", tone: "info" },
  hr: { label: "HR", tone: "neutral" },
};

/**
 * Pemanggil Super Admin HR menurut baris dirinya sendiri di daftar (sumber yang sama dengan daftar yang tampil). Hanya
 * menentukan tombol yang ditampilkan; server tetap menolak HR biasa (403) dan Super Admin terakhir (409 `3134`).
 */
export function sayaSuperAdmin(daftar: readonly AnggotaHr[]): boolean {
  return daftar.some((a) => a.is_self && a.role === "super_admin" && a.status === "active");
}

/** Aksi peran yang ditawarkan untuk satu baris (hanya untuk Super Admin): naikkan, turunkan, atau mundur. */
export type AksiPeran = "naikkan" | "turunkan" | "mundur";

/** Jumlah Super Admin HR aktif di daftar (undangan yang belum aktivasi tidak dihitung, sama dengan penjaga server). */
export function jumlahSuperAdminAktif(daftar: readonly AnggotaHr[]): number {
  return daftar.filter((a) => a.role === "super_admin" && a.status === "active").length;
}

/**
 * Mundur hanya ditawarkan bila masih ada Super Admin HR aktif lain (tanpa jalan buntu bagi HR); server tetap menolak
 * Super Admin terakhir (409 `3134`) untuk balapan, misalnya Super Admin lain dicabut sesaat sebelumnya.
 */
export function aksiPeran(a: AnggotaHr, superAdminAktif: number): AksiPeran | null {
  if (a.status === "inactive") return null;
  if (a.role === "hr") return "naikkan";
  if (!a.is_self) return "turunkan";
  return superAdminAktif > 1 ? "mundur" : null;
}

/** HR dapat dinonaktifkan dari UI bila bukan diri sendiri dan belum nonaktif (server tetap memvalidasi). */
export function dapatDinonaktifkan(a: AnggotaHr): boolean {
  // Undangan yang masih diproses belum dapat dinonaktifkan (server menolak 409).
  return !a.is_self && a.status !== "inactive" && a.status !== "invitation_processing";
}

export function namaTampil(a: AnggotaHr): string {
  const nama = a.full_name?.trim();
  return nama === undefined || nama === "" ? a.email : nama;
}

/**
 * Pesan tunggal setelah undangan diterima (202). Server menjawab sama untuk email baru dan email yang sudah
 * terdaftar (anti-enumerasi, KEPUTUSAN-306): UI tidak boleh membedakan keduanya dan tidak menyebut email.
 */
export const PESAN_UNDANGAN_DIPROSES =
  "Undangan sedang diproses. Bila email valid, penerima akan menerima tautan aktivasi yang berlaku 24 jam.";

/** Batas panjang email di kontrak (`maxLength` 254). */
export const EMAIL_MAKS = 254;

/** Bantuan di klien saja: bentuk dasar `x@y.z` tanpa spasi. Server tetap penentu validitas (422). */
export function emailTampakValid(email: string): boolean {
  const e = email.trim();
  return e.length > 0 && e.length <= EMAIL_MAKS && /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(e);
}
