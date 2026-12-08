/**
 * Perhitungan tampilan Beranda staf dan angka di tab (CR-055, arah 4 hijau). Murni: tanpa panggilan API. Sumber angka
 * hanya endpoint yang sudah ada (halaman pertama antrean, `limit` 20, `has_more`, tanpa total; daftar Persetujuan
 * Keuangan; ringkasan mutasi). Total pasti dan kartu "Invoice lewat jatuh tempo" / "Keputusan Anda 7 hari" menunggu API
 * (owner memilih opsi B, Telegram 2026-12-08 07:53 UTC); bentuknya sudah disiapkan di sini sebagai data opsional.
 */

/** Ringkasan satu antrean. `total` diisi hanya bila API memberi total pasti (belum ada; opsi B). */
export interface RingkasAntrean<T> {
  readonly items: readonly T[];
  readonly hasMore: boolean;
  readonly total?: number;
}

/**
 * Angka antrean: total pasti bila ada; tanpa total dan masih ada halaman berikutnya, banyak butir yang dimuat + "+"
 * (halaman penuh = "20+", selalu batas bawah yang benar).
 */
export function labelJumlah(r: { readonly items: readonly unknown[]; readonly hasMore: boolean; readonly total?: number }): string {
  if (r.total !== undefined) return String(r.total);
  return r.hasMore ? `${String(r.items.length)}+` : String(r.items.length);
}

/** Angka untuk dijumlah (batang sebaran): total pasti, atau banyaknya butir yang dimuat. */
export function nilaiJumlah(r: { readonly items: readonly unknown[]; readonly total?: number }): number {
  return r.total ?? r.items.length;
}

/** Lama menunggu dalam menit sejak `iso` (negatif atau tidak sah = 0). */
export function menitSejak(iso: string, sekarang: number): number {
  const t = new Date(iso).getTime();
  if (Number.isNaN(t)) return 0;
  return Math.max(0, Math.floor((sekarang - t) / 60_000));
}

/** "6 j 19 m" di bawah sehari, "1 hari 3 j" sejak sehari (mockup arah 4 hijau). */
export function formatLama(menit: number): string {
  const m = Math.max(0, Math.floor(menit));
  const hari = Math.floor(m / 1440);
  const jam = Math.floor((m % 1440) / 60);
  if (hari > 0) return `${String(hari)} hari ${String(jam)} j`;
  return `${String(jam)} j ${String(m % 60).padStart(2, "0")} m`;
}

/** Persen cincin umur relatif terhadap pengajuan terlama yang dimuat (bukan SLA: target SLA tidak ada di PRD). */
export function persenUmur(menit: number, terlama: number): number {
  if (terlama <= 0) return 100;
  return Math.max(4, Math.min(100, Math.round((menit / terlama) * 100)));
}

/** Jam WIB "14.20 WIB" (zona tetap, tidak bergantung peramban). */
export function jamWib(d: Date): string {
  const s = new Intl.DateTimeFormat("id-ID", { timeZone: "Asia/Jakarta", hour: "2-digit", minute: "2-digit", hourCycle: "h23" }).format(d);
  return `${s} WIB`;
}

/** "Selasa, 8 Desember 2026" di WIB. */
export function tanggalPanjangWib(d: Date): string {
  return new Intl.DateTimeFormat("id-ID", { timeZone: "Asia/Jakarta", weekday: "long", day: "numeric", month: "long", year: "numeric" }).format(d);
}

/** Salam menurut jam WIB: pagi < 11, siang < 15, sore < 18, selebihnya malam. */
export function salam(d: Date): string {
  const jam = Number(new Intl.DateTimeFormat("en-GB", { timeZone: "Asia/Jakarta", hour: "2-digit", hourCycle: "h23" }).format(d));
  if (jam >= 4 && jam < 11) return "Selamat pagi";
  if (jam >= 11 && jam < 15) return "Selamat siang";
  if (jam >= 15 && jam < 18) return "Selamat sore";
  return "Selamat malam";
}

/** Inisial avatar dari email staf: huruf pertama dua bagian pertama sebelum `@` (pemisah `.`, `_`, `-`). */
export function inisialEmail(email: string): string {
  const lokal = email.split("@")[0] ?? "";
  const bagian = lokal.split(/[._-]+/).filter((b) => b.length > 0);
  const hasil = (bagian.length >= 2 ? `${(bagian[0] ?? "").charAt(0)}${(bagian[1] ?? "").charAt(0)}` : lokal.slice(0, 2)).toUpperCase();
  return hasil === "" ? "?" : hasil;
}

/**
 * Data kartu yang menunggu API (opsi B). Kartu hanya tampil bila datanya ada; tanpa data tidak ada kotak kosong dan
 * tidak ada angka karangan. Penyambungannya ke endpoint dilakukan setelah kontrak API terbit.
 */
export interface InvoiceLewatJatuhTempo {
  readonly jumlah: number;
}
export interface KeputusanTujuhHari {
  readonly total: number;
  /** Tujuh hari, terlama dulu: label hari pendek ("Rab") dan jumlah keputusan. */
  readonly perHari: readonly { readonly label: string; readonly jumlah: number }[];
}
