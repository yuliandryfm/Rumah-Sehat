import type { InvoiceTerlambatApi, KeputusanApi } from "./klien.ts";

/**
 * Perhitungan tampilan Beranda staf dan angka di tab (CR-055, arah 4 hijau). Murni: tanpa panggilan API. Jumlah persis
 * dan tertua menunggu dari `work-queue-summary` (opsi B, KEPUTUSAN-1577/1584); bila ringkasan gagal, angka kembali ke
 * halaman pertama antrean (`limit` 20, `has_more`) sebagai batas bawah "N+".
 */

/** Ringkasan satu antrean. `total` dan `tertua` diisi hanya bila `work-queue-summary` berhasil. */
export interface RingkasAntrean<T> {
  readonly items: readonly T[];
  readonly hasMore: boolean;
  readonly total?: number;
  /** Waktu item terlama mulai menunggu (ISO); `null` = antrean kosong; tidak ada = ringkasan tidak tersedia. */
  readonly tertua?: string | null;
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

const HARI_PENDEK = ["Min", "Sen", "Sel", "Rab", "Kam", "Jum", "Sab"] as const;

/** Nama hari pendek ("Rab") dari tanggal kalender WIB `YYYY-MM-DD` (tanpa zona waktu peramban). */
export function labelHariPendek(tanggal: string): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(tanggal);
  if (m === null) return "";
  const hari = new Date(Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3]))).getUTCDay();
  return HARI_PENDEK[hari] ?? "";
}

/** Invoice B2B lewat jatuh tempo (`overdue-invoice-summary`): jumlah, total, dan paling banyak 5 invoice terlama. */
export interface InvoiceLewatJatuhTempo {
  readonly jumlah: number;
  readonly total: number;
  readonly items: readonly {
    readonly id: string;
    readonly nomor: string;
    readonly perusahaan: string;
    readonly hariLewat: number;
    readonly total: number;
  }[];
}

export function invoiceDariApi(d: InvoiceTerlambatApi): InvoiceLewatJatuhTempo {
  return {
    jumlah: d.overdue_count,
    total: d.overdue_total_idr,
    items: d.items.slice(0, 5).map((i) => ({
      id: i.b2b_invoice_id,
      nomor: i.invoice_number,
      perusahaan: i.company_legal_name,
      hariLewat: i.days_overdue,
      total: i.total_idr,
    })),
  };
}

/** Keputusan pemanggil 7 hari. */
export interface KeputusanTujuhHari {
  readonly total: number;
  /** Tujuh hari WIB, terlama dulu: label hari pendek ("Rab"), tanggal, dan jumlah keputusan. */
  readonly perHari: readonly { readonly tanggal: string; readonly label: string; readonly jumlah: number }[];
  /** Jumlah 7 hari per jenis keputusan yang berlaku untuk sub-peran (urutan API). */
  readonly rincian: readonly { readonly label: string; readonly jumlah: number }[];
  /** Deret harian per jenis keputusan (kode API), untuk memecah kartu per aplikasi Back Office (CR-063). */
  readonly seri?: readonly { readonly jenis: string; readonly perHari: readonly number[]; readonly total: number }[];
}

const LABEL_KEPUTUSAN: Readonly<Record<string, string>> = {
  identity_verification: "Verifikasi identitas",
  corporate_verification: "Verifikasi perusahaan",
  corporate_access_recovery: "Pemulihan akses HR",
  finance_approval: "Persetujuan Keuangan",
};

export function keputusanDariApi(d: KeputusanApi): KeputusanTujuhHari {
  return {
    total: d.total,
    perHari: d.dates.map((t, i) => ({ tanggal: t, label: labelHariPendek(t), jumlah: d.daily_totals[i] ?? 0 })),
    rincian: d.series.map((x) => ({ label: LABEL_KEPUTUSAN[x.decision_type] ?? x.decision_type, jumlah: x.total })),
    seri: d.series.map((x) => ({ jenis: x.decision_type, perHari: x.daily_counts, total: x.total })),
  };
}

/**
 * Aplikasi Back Office tiap jenis keputusan (CR-063, KEPUTUSAN-1850): sama dengan aplikasi rute antrean yang
 * menghasilkan keputusan itu (backend `DecisionKind::app`).
 */
const APLIKASI_JENIS_KEPUTUSAN: Readonly<Record<string, string>> = {
  identity_verification: "patient_app",
  corporate_verification: "corporate_web",
  corporate_access_recovery: "corporate_web",
  finance_approval: "general",
};

/**
 * Kartu "Keputusan Anda" untuk satu aplikasi: total, garis harian, dan rincian dihitung ulang dari jenis keputusan
 * milik aplikasi itu. Jenis yang tidak dikenal dibuang (gagal tertutup). Tanpa deret per jenis, data apa adanya.
 */
export function keputusanUntukAplikasi(k: KeputusanTujuhHari, aplikasi: string): KeputusanTujuhHari {
  if (k.seri === undefined) return k;
  const seri = k.seri.filter((x) => APLIKASI_JENIS_KEPUTUSAN[x.jenis] === aplikasi);
  return {
    total: seri.reduce((n, x) => n + x.total, 0),
    perHari: k.perHari.map((h, i) => ({ ...h, jumlah: seri.reduce((n, x) => n + (x.perHari[i] ?? 0), 0) })),
    rincian: seri.map((x) => ({ label: LABEL_KEPUTUSAN[x.jenis] ?? x.jenis, jumlah: x.total })),
    seri,
  };
}
