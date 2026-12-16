import type { BadgeTone } from "@rs/ui";
import { formatTanggal } from "../pesanan/model.ts";
import { LABEL_STATUS } from "../verifikasi/model.ts";
import type { RingkasanBeranda, Saya } from "./klien.ts";

/**
 * Turunan tampilan dasbor Beranda perusahaan Aktif (KEPUTUSAN-1439) dan kartu perusahaan/identitas HR di kerangka
 * (TD-500). Semua angka dari server (`GET /v1/corporate/home-summary`); di sini hanya teks dan format, tidak ada angka
 * yang dihitung dari satu halaman daftar atau dikarang. Tanpa data kesehatan (BR-143).
 */

const HARI = ["Minggu", "Senin", "Selasa", "Rabu", "Kamis", "Jumat", "Sabtu"] as const;
const BULAN_PENDEK = ["Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des"] as const;

function urai(tanggal: string): { readonly t: number; readonly b: number; readonly h: number } | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(tanggal);
  if (m === null) return null;
  return { t: Number(m[1]), b: Number(m[2]), h: Number(m[3]) };
}

/** `2026-12-07` (tanggal WIB dari server) menjadi `Senin, 7 Desember 2026`; format lain tampil apa adanya. */
export function formatTanggalHari(tanggal: string): string {
  const d = urai(tanggal);
  if (d === null) return tanggal;
  // Hari dihitung dari tanggal kalender itu sendiri (UTC), bukan dari zona waktu peramban.
  const hari = HARI[new Date(Date.UTC(d.t, d.b - 1, d.h)).getUTCDay()];
  return hari === undefined ? formatTanggal(tanggal) : `${hari}, ${formatTanggal(tanggal)}`;
}

/** `2026-12-04` menjadi `4 Des 2026` (kartu dan baris padat). */
export function formatTanggalPendek(tanggal: string): string {
  const d = urai(tanggal);
  const bulan = d === null ? undefined : BULAN_PENDEK[d.b - 1];
  if (d === null || bulan === undefined) return tanggal;
  return `${String(d.h)} ${bulan} ${String(d.t)}`;
}

/** Jam (0-23) saat ini di WIB, apa pun zona waktu peramban. */
export function jamWib(sekarang: Date): number {
  const jam = new Intl.DateTimeFormat("en-GB", { hour: "2-digit", hourCycle: "h23", timeZone: "Asia/Jakarta" }).format(sekarang);
  const n = Number(jam);
  return Number.isInteger(n) && n >= 0 && n <= 23 ? n : 12;
}

/** Salam menurut jam WIB: pagi 04.00-10.59, siang 11.00-14.59, sore 15.00-17.59, malam selainnya. */
export function salam(jam: number): string {
  if (jam >= 4 && jam < 11) return "Selamat pagi";
  if (jam >= 11 && jam < 15) return "Selamat siang";
  if (jam >= 15 && jam < 18) return "Selamat sore";
  return "Selamat malam";
}

/** Kata pertama nama HR untuk salam; tanpa nama = salam saja (tidak dikarang). */
export function sapaan(jam: number, nama: string | null | undefined): string {
  const depan = (nama ?? "").trim().split(/\s+/)[0] ?? "";
  return depan === "" ? salam(jam) : `${salam(jam)}, ${depan}`;
}

/** Kartu perusahaan di navigasi samping: nama badan usaha dan badge status (label sama dengan halaman verifikasi). */
export function kartuPerusahaan(s: Saya): { readonly nama: string; readonly status: { readonly label: string; readonly tone: BadgeTone } } {
  const status: string = s.company.status;
  const label = Object.hasOwn(LABEL_STATUS, status)
    ? LABEL_STATUS[status as keyof typeof LABEL_STATUS]
    : { label: "Status belum diketahui", tone: "neutral" as const };
  return { nama: s.company.legal_name, status: label };
}

/** Identitas HR di kepala; hanya bila nama ada. */
export function identitasHr(s: Saya): { readonly nama: string } | undefined {
  const nama = s.hr.full_name?.trim() ?? "";
  return nama === "" ? undefined : { nama };
}

/** Jumlah semua pesanan (semua status UP-80) dari hitungan server. */
export function jumlahPesanan(o: RingkasanBeranda["orders"]): number {
  return o.awaiting_payment + o.paid_awaiting_schedule + o.scheduled + o.completed + o.cancelled + o.closed_manually;
}

/** Rincian pesanan per status yang tidak nol, urutan UP-80, misalnya `2 menunggu pembayaran · 1 terjadwal`. */
export function rincianPesanan(o: RingkasanBeranda["orders"]): string {
  const bagian: [number, string][] = [
    [o.awaiting_payment, "menunggu pembayaran"],
    [o.paid_awaiting_schedule, "lunas, menunggu jadwal"],
    [o.scheduled, "terjadwal"],
    [o.completed, "selesai"],
    [o.cancelled, "dibatalkan"],
    [o.closed_manually, "ditutup manual"],
  ];
  const isi = bagian.filter(([n]) => n > 0).map(([n, t]) => `${String(n)} ${t}`);
  return isi.length === 0 ? "Belum ada pesanan" : isi.join(" · ");
}

/** Angka dengan pemisah ribuan titik (tanpa bergantung ICU peramban), misalnya `1.240`. */
export function formatAngka(n: number): string {
  const digit = String(Math.abs(Math.trunc(n))).replace(/\B(?=(\d{3})+(?!\d))/g, ".");
  return `${n < 0 ? "-" : ""}${digit}`;
}
