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
