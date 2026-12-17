import type { BackofficeComponents } from "@rs/api-client";

type S = BackofficeComponents["schemas"];

export type StatusRekening = S["SettlementStatusDto"];
export type AlasanTolakRekening = S["SettlementRejectReasonDto"];
export type JenisBiaya = S["FeeKindDto"];
export type PerlakuanPajak = S["TaxTreatment"];

export interface Label {
  readonly label: string;
  readonly tone: "neutral" | "info" | "success" | "warning" | "danger";
}

/** Status rekening settlement (DD A5.4 CR-057). */
export const LABEL_STATUS_REKENING: Readonly<Record<StatusRekening, Label>> = {
  pending_approval: { label: "Menunggu persetujuan", tone: "warning" },
  active: { label: "Aktif", tone: "success" },
  rejected: { label: "Ditolak", tone: "danger" },
  superseded: { label: "Digantikan", tone: "neutral" },
};

/** Alasan penolakan rekening (daftar tertutup; label DRAF menunggu tinjauan Keuangan). */
export const ALASAN_TOLAK_REKENING: readonly { readonly kode: AlasanTolakRekening; readonly label: string }[] = [
  { kode: "gateway_not_verified", label: "Status di DOKU belum Verified" },
  { kode: "data_mismatch", label: "Data rekening tidak cocok dengan DOKU atau dokumen" },
  { kode: "document_invalid", label: "Dokumen kepemilikan tidak sah atau tidak terbaca" },
  { kode: "other", label: "Alasan lain" },
];

export function labelAlasanTolak(k: AlasanTolakRekening | null | undefined): string | null {
  return k === null || k === undefined ? null : (ALASAN_TOLAK_REKENING.find((a) => a.kode === k)?.label ?? null);
}

export const LABEL_JENIS_BIAYA: Readonly<Record<JenisBiaya, string>> = {
  platform_fee: "Biaya platform Ruang Sehat",
  payment_fee: "Biaya layanan pembayaran",
};

export const LABEL_PERLAKUAN: Readonly<Record<PerlakuanPajak, string>> = {
  taxable: "Kena PPN",
  exempt: "Bebas PPN",
};

/** Status PKP; kosong = profil pajak belum diisi (pesanan korporat ditolak, tidak pernah 0% diam-diam). */
export function labelPkp(pkp: boolean | null | undefined): Label {
  if (pkp === null || pkp === undefined) return { label: "Profil pajak belum diisi", tone: "warning" };
  return pkp ? { label: "PKP", tone: "info" } : { label: "Bukan PKP", tone: "neutral" };
}

export function labelPerjanjian(berlaku: boolean | null | undefined): Label {
  if (berlaku === null || berlaku === undefined) return { label: "Perjanjian belum ditandai", tone: "warning" };
  return berlaku ? { label: "Perjanjian korporat berlaku", tone: "success" } : { label: "Perjanjian korporat tidak berlaku", tone: "neutral" };
}

/** Nomor dirapikan: hanya angka. */
export function hanyaAngka(v: string): string {
  return v.replace(/\D/g, "");
}

/** NPWP 16 angka (titik, tanda hubung, spasi diabaikan); kosong boleh bila bukan PKP. */
export function npwpSah(v: string): boolean {
  return /^\d{16}$/.test(hanyaAngka(v));
}

/** Nomor rekening 5 sampai 34 angka (spasi dan tanda hubung diabaikan), sama dengan validasi server. */
export function nomorRekeningSah(v: string): boolean {
  const d = v.replace(/[\s-]/g, "");
  return /^\d{5,34}$/.test(d);
}

/** ID settlement DOKU: 1 sampai 64 huruf, angka, atau `_ . : -`. */
export function idSettlementSah(v: string): boolean {
  return /^[A-Za-z0-9_.:-]{1,64}$/.test(v.trim());
}

/** Nama dibandingkan tanpa beda huruf besar, spasi ganda, dan tanda baca umum (sama dengan server; hanya petunjuk). */
export function namaSama(a: string, b: string): boolean {
  const norm = (s: string) =>
    s
      .replace(/[.,'"()]/g, " ")
      .split(/\s+/)
      .filter((x) => x !== "")
      .join(" ")
      .toUpperCase();
  return norm(a) === norm(b);
}

// ---------------------------------------------------------------- tarif biaya layanan pembayaran (CR-057 Paket 1C)

export type JenisTarif = S["PaymentFeeTypeDto"];
/** Pembebanan segmen korporat (ADR-036 butir 5). */
export type Pembebanan = S["CorporateChargedToDto"];
/** Pembebanan segmen pasien (AB-12, KEPUTUSAN-1802). */
export type PembebananPasien = S["PatientChargedToDto"];
export type TarifMetode = S["PaymentMethodFeeDto"];

/**
 * Kelompok metode di formulir. Korporat hanya `va`, `qris`, `kartu` ([USER] P3). Pasien juga `lain` (kode DOKU lain,
 * misalnya e-wallet) karena daftar metode pasien belum ditetapkan (AB-25, PT-36).
 */
export type KelompokMetode = "va" | "qris" | "kartu" | "lain";

/** Segmen pembayar tarif (`payment_method_fee.segment`). */
export type Segmen = "pasien" | "korporat";

/** Teks dan aturan tampilan per segmen. Aturan pembebanan sebenarnya diperiksa server (`1001`). */
export interface KonfigSegmen {
  readonly label: string;
  /** Siapa yang membayar, untuk kalimat ("pasien", "HR"). */
  readonly pembayar: string;
  /** Pihak yang dipotong MDR QRIS ("klinik", "rekanan"). */
  readonly rekanan: string;
  /** Dasar persentase. */
  readonly dasar: string;
  /** Contoh dasar untuk pratinjau (ilustrasi hitungan, bukan angka bisnis). */
  readonly contohDasar: number;
  readonly kelompok: readonly KelompokMetode[];
  readonly bantu: string;
  readonly tanpaTarif: string;
}

export const SEGMEN: Readonly<Record<Segmen, KonfigSegmen>> = {
  pasien: {
    label: "Pasien",
    pembayar: "pasien",
    rekanan: "rekanan",
    dasar: "harga layanan",
    contohDasar: 150_000,
    kelompok: ["va", "qris", "kartu", "lain"],
    bantu:
      "Tarif per metode untuk pembayaran pesanan pasien di aplikasi. Biaya metode selain QRIS ditambahkan ke total yang dibayar pasien dan tampil sebelum pasien membayar. QRIS tanpa biaya bagi pasien; MDR-nya dipotong dari bagian rekanan.",
    tanpaTarif: "Pasien belum dapat membayar pesanan di aplikasi. Metode tanpa tarif berlaku tidak ditawarkan.",
  },
  korporat: {
    label: "Korporat",
    pembayar: "HR",
    rekanan: "klinik",
    dasar: "total invoice",
    contohDasar: 10_000_000,
    kelompok: ["va", "qris", "kartu"],
    bantu:
      "Tarif per metode untuk pembayaran invoice korporat. Biaya metode selain QRIS ditambahkan ke tagihan HR; biaya QRIS tidak dibebankan ke HR dan dipotong dari bagian klinik.",
    tanpaTarif: "HR belum dapat memilih metode pembayaran. Metode tanpa tarif berlaku tidak ditawarkan.",
  },
};

export const LABEL_JENIS_TARIF: Readonly<Record<JenisTarif, string>> = {
  none: "Tanpa biaya",
  fixed: "Nominal tetap",
  percent: "Persentase",
  fixed_plus_percent: "Nominal tetap + persentase",
};

/** Label jenis tarif dengan dasar persentase segmen: "Persentase dari harga layanan". */
export function labelJenisTarif(jenis: JenisTarif, segmen: Segmen): string {
  return jenis === "percent" ? `Persentase dari ${SEGMEN[segmen].dasar}` : LABEL_JENIS_TARIF[jenis];
}

/** Siapa yang menanggung biaya metode (ADR-036 butir 5): QRIS dipotong dari bagian klinik, metode lain ke HR. */
export const LABEL_PEMBEBANAN: Readonly<Record<Pembebanan, Label>> = {
  payer: { label: "Ditambahkan ke tagihan HR", tone: "info" },
  partner_share: { label: "Dipotong dari bagian klinik", tone: "neutral" },
};

/** Segmen pasien (AB-12): QRIS dipotong dari bagian rekanan, metode lain ditambahkan ke total pasien. */
export const LABEL_PEMBEBANAN_PASIEN: Readonly<Record<PembebananPasien, Label>> = {
  patient: { label: "Ditambahkan ke total pasien", tone: "info" },
  partner_share: { label: "Dipotong dari bagian rekanan", tone: "neutral" },
};

/** Label pembebanan sesuai segmen; kode di luar segmennya (tidak pernah dikirim server) = netral apa adanya. */
export function labelPembebanan(segmen: Segmen, kode: string): Label {
  const peta: Readonly<Record<string, Label>> = segmen === "pasien" ? LABEL_PEMBEBANAN_PASIEN : LABEL_PEMBEBANAN;
  return peta[kode] ?? { label: kode, tone: "neutral" };
}

/** Teks isian kode menjadi kode DOKU: huruf besar, spasi atau tanda hubung menjadi `_`. */
function rapikanKode(v: string): string {
  return v.trim().toUpperCase().replace(/[\s-]+/g, "_");
}

/**
 * Kode metode DOKU (`payment_method_types`); kode bank VA huruf besar, angka, garis bawah. Untuk `lain`, `isian` adalah
 * kode metode lengkap.
 */
export function kodeMetode(kelompok: KelompokMetode, isian: string): string {
  if (kelompok === "qris") return "QRIS";
  if (kelompok === "kartu") return "CREDIT_CARD";
  if (kelompok === "lain") return rapikanKode(isian);
  return `VIRTUAL_ACCOUNT_${rapikanKode(isian)}`;
}

/** Kode metode lain sah: format kode penyedia sama dengan server (`^[A-Z][A-Z0-9_]{1,63}$`), bukan QRIS. */
export function kodeLainSah(isian: string): boolean {
  const k = kodeMetode("lain", isian);
  return /^[A-Z][A-Z0-9_]{1,63}$/.test(k) && k !== "QRIS";
}

/** Kode bank VA sah: huruf besar/kecil, angka, garis bawah, spasi atau tanda hubung (dirapikan menjadi `_`). */
export function kodeBankSah(bank: string): boolean {
  const k = kodeMetode("va", bank);
  return /^VIRTUAL_ACCOUNT_[A-Z0-9_]+$/.test(k) && k.length <= 64 && !k.endsWith("_");
}

/** Pembebanan mengikuti metode: QRIS ke bagian klinik, selain itu ke HR (server menolak kombinasi lain, US-1927 AC2). */
export function pembebananUntuk(kelompok: KelompokMetode): Pembebanan {
  return kelompok === "qris" ? "partner_share" : "payer";
}

/** Pembebanan segmen pasien (AB-12): QRIS ke bagian rekanan, selain itu ditambahkan ke total pasien. */
export function pembebananPasienUntuk(kelompok: KelompokMetode): PembebananPasien {
  return kelompok === "qris" ? "partner_share" : "patient";
}

/**
 * Persen dengan paling banyak dua desimal (koma atau titik) menjadi basis poin: `0,7` -> 70. Di luar 0-100 atau format
 * lain -> `undefined`.
 */
export function persenKeBp(v: string): number | undefined {
  const m = /^(\d{1,3})(?:[.,](\d{1,2}))?$/.exec(v.trim());
  if (m === null) return undefined;
  const bp = Number(m[1]) * 100 + Number((m[2] ?? "").padEnd(2, "0"));
  return bp <= 10_000 ? bp : undefined;
}

/** Basis poin ke teks persen Indonesia: 70 -> `0,7%`, 250 -> `2,5%`. */
export function bpKePersen(bp: number): string {
  const utuh = Math.trunc(bp / 100);
  const sisa = String(bp % 100).padStart(2, "0").replace(/0+$/, "");
  return `${String(utuh)}${sisa === "" ? "" : `,${sisa}`}%`;
}

function rupiah(n: number): string {
  return `Rp${String(Math.trunc(n)).replace(/\B(?=(\d{3})+(?!\d))/g, ".")}`;
}

/** Ringkasan tarif untuk tabel: `Rp4.000`, `0,7%`, `Rp1.000 + 0,25%`, atau `Tanpa biaya`. */
export function ringkasTarif(t: Pick<TarifMetode, "fee_type" | "fixed_idr" | "percent_bp">): string {
  const tetap = rupiah(t.fixed_idr ?? 0);
  const persen = bpKePersen(t.percent_bp ?? 0);
  switch (t.fee_type) {
    case "none":
      return "Tanpa biaya";
    case "fixed":
      return tetap;
    case "percent":
      return persen;
    case "fixed_plus_percent":
      return `${tetap} + ${persen}`;
  }
}

/**
 * Contoh biaya atas `dasar` (total invoice atau harga layanan) dengan rumus server (tetap + persen dibulatkan setengah ke atas ke Rupiah
 * penuh). Hanya pratinjau di formulir; nilai yang dibayar selalu dihitung server.
 */
export function contohBiaya(t: Pick<TarifMetode, "fee_type" | "fixed_idr" | "percent_bp">, dasar: number): number {
  const tetap = t.fee_type === "fixed" || t.fee_type === "fixed_plus_percent" ? (t.fixed_idr ?? 0) : 0;
  const bp = t.fee_type === "percent" || t.fee_type === "fixed_plus_percent" ? (t.percent_bp ?? 0) : 0;
  return tetap + Math.floor((dasar * bp + 5_000) / 10_000);
}

/**
 * Nilai `datetime-local` (dibaca sebagai WIB) menjadi RFC 3339 `+07:00`; kosong = berlaku segera (`null`).
 * Mengembalikan `undefined` bila format tidak sah.
 */
export function berlakuMulaiKeIso(v: string): string | null | undefined {
  const t = v.trim();
  if (t === "") return null;
  const m = /^(\d{4}-\d{2}-\d{2})T(\d{2}:\d{2})$/.exec(t);
  if (m === null) return undefined;
  return `${m[1] ?? ""}T${m[2] ?? ""}:00+07:00`;
}

/** Batas margin nominal = batas Rupiah API (`fixed_idr`, DD A6.1). */
export const MARGIN_NOMINAL_MAKS = 999_999_999_999;

/**
 * Persen margin dari isian ("15", "12,5", "12.75") ke basis poin (US-809 AC1: 0-100%, paling banyak dua desimal).
 * `null` bila bukan angka sah atau di luar batas; pemeriksaan sebenarnya di API.
 */
export function persenMarginKeBp(teks: string): number | null {
  const t = teks.trim().replace(",", ".");
  const m = /^(\d{1,3})(?:\.(\d{1,2}))?$/.exec(t);
  if (m === null) return null;
  const bp = Number(m[1]) * 100 + Number((m[2] ?? "").padEnd(2, "0"));
  return bp <= 10_000 ? bp : null;
}

/** Nominal Rupiah dari isian (titik pemisah ribuan diabaikan). `null` bila bukan bilangan bulat sah. */
export function nominalRupiah(teks: string): number | null {
  const t = teks.trim().replace(/[.\s]/g, "");
  if (!/^\d{1,12}$/.test(t)) return null;
  const n = Number(t);
  return n <= MARGIN_NOMINAL_MAKS ? n : null;
}

/** Basis poin ke teks persen Indonesia: 1500 -> "15%", 1250 -> "12,5%". */
export function teksPersen(bp: number): string {
  return `${(bp / 100).toLocaleString("id-ID", { maximumFractionDigits: 2 })}%`;
}

/** Label satu baris margin: "15% dari harga rekanan" atau "Rp25.000 per peserta". */
export function labelMargin(m: { readonly margin_type: string; readonly percent_bp?: number | null; readonly fixed_idr?: number | null }): string {
  if (m.margin_type === "percent" && typeof m.percent_bp === "number") return `${teksPersen(m.percent_bp)} dari harga rekanan`;
  if (m.margin_type === "fixed" && typeof m.fixed_idr === "number") return `Rp${m.fixed_idr.toLocaleString("id-ID")} per peserta`;
  return "Margin tidak dikenal";
}

/** Jenis rekanan yang dapat diberi biaya rekanan (US-810 AC1): klinik dan lab. Penegakan sebenarnya di API. */
export function bolehBiayaRekanan(jenisRekanan: string): boolean {
  return jenisRekanan === "clinic" || jenisRekanan === "lab";
}

/** Pilihan jenis biaya rekanan (US-810 AC1, DD A6.2) beserta labelnya, urutan tampilan formulir. */
export const JENIS_BIAYA_REKANAN = [
  { kode: "monthly_subscription", label: "Langganan per bulan" },
  { kode: "per_registration", label: "Per pendaftaran" },
  { kode: "none", label: "Tidak ada biaya rekanan" },
] as const;

export type JenisBiayaRekanan = (typeof JENIS_BIAYA_REKANAN)[number]["kode"];

/** Label satu baris biaya rekanan: "Rp500.000 per bulan", "Rp25.000 per pendaftaran", atau "Tidak ada biaya rekanan". */
export function labelBiayaRekanan(b: { readonly fee_type: string; readonly amount_idr?: number | null }): string {
  if (b.fee_type === "none") return "Tidak ada biaya rekanan";
  if (typeof b.amount_idr !== "number") return "Biaya rekanan tidak dikenal";
  if (b.fee_type === "monthly_subscription") return `${rupiah(b.amount_idr)} per bulan`;
  if (b.fee_type === "per_registration") return `${rupiah(b.amount_idr)} per pendaftaran`;
  return "Biaya rekanan tidak dikenal";
}
