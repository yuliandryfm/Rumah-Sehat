import { bacaData, type BackofficeComponents } from "@rs/api-client";
import type { ProfilAdmin } from "../komponen/KerangkaBackoffice.tsx";
import { KODE_APLIKASI, type KodeAplikasi, type SubPeran } from "./navigasi.ts";

/** Kode sub-peran menurut kontrak `openapi/backoffice.json` (`AdminProfileSubRole`). */
export type KodeSubPeran = BackofficeComponents["schemas"]["AdminProfileSubRole"];

/**
 * Kode sub-peran API (`rs_admin_role.sub_role`, `GET /backoffice/v1/me`) → label sub-peran di navigasi (PRD §3.1
 * `[UP-18]`). Kode yang tidak ada di sini diabaikan (tidak menampilkan menu apa pun), sama dengan API Rust yang
 * mengabaikan kode tidak dikenal (KEPUTUSAN-622). Bertipe kontrak: kode baru di OpenAPI tanpa label gagal typecheck.
 */
export const LABEL_SUB_PERAN: Readonly<Record<KodeSubPeran, SubPeran>> = {
  super_admin: "Super Admin",
  verifier: "Verifikator",
  customer_service: "Layanan Pelanggan",
  finance: "Keuangan",
  content: "Konten",
  auditor: "Auditor",
  privacy_officer: "Petugas PDP",
};

const BATAS_EMAIL = 320;

function adalahKode(k: string): k is KodeSubPeran {
  return Object.hasOwn(LABEL_SUB_PERAN, k);
}

/** Kode aplikasi Back Office menurut kontrak (`AdminProfileApp`); kode baru di OpenAPI tanpa entri gagal typecheck. */
const APLIKASI_KONTRAK: Readonly<Record<BackofficeComponents["schemas"]["AdminProfileApp"], KodeAplikasi>> = {
  patient_app: "patient_app",
  practitioner_app: "practitioner_app",
  corporate_web: "corporate_web",
  partner_portal: "partner_portal",
  public_site: "public_site",
  general: "general",
};

function adalahAplikasi(k: string): k is KodeAplikasi {
  return Object.hasOwn(APLIKASI_KONTRAK, k);
}

/**
 * Aplikasi Back Office dari profil (CR-063), urut tampilan. Isian tidak ada atau bukan larik string = tanpa aplikasi
 * (gagal-tertutup: tidak ada menu aplikasi); kode tidak dikenal diabaikan seperti sub-peran.
 */
export function aplikasiDariKode(kode: unknown): readonly KodeAplikasi[] {
  if (!Array.isArray(kode) || !kode.every((k): k is string => typeof k === "string")) return [];
  return KODE_APLIKASI.filter((a) => kode.some((k) => adalahAplikasi(k) && APLIKASI_KONTRAK[k] === a));
}

/**
 * Profil admin dari respons `GET /backoffice/v1/me` (TD-89(a)). Gagal-tertutup (KEPUTUSAN-621): status selain
 * 200, badan yang bentuknya tidak sesuai kontrak, atau email kosong menghasilkan `null`, sehingga hanya menu
 * untuk semua admin yang tampil. Menu hanya kemudahan tampilan; otorisasi tetap di API Rust (ADR-012).
 */
export function profilDariRespons(status: number, badan: unknown): ProfilAdmin | null {
  if (status !== 200 || typeof badan !== "object" || badan === null) return null;
  const data = bacaData(badan);
  if (typeof data !== "object" || data === null) return null;
  const { email, sub_roles: kode, apps } = data as { email?: unknown; sub_roles?: unknown; apps?: unknown };
  if (typeof email !== "string" || email.length === 0 || email.length > BATAS_EMAIL) return null;
  if (!Array.isArray(kode) || !kode.every((k): k is string => typeof k === "string")) return null;
  const subPeran: SubPeran[] = [];
  for (const k of kode) {
    if (!adalahKode(k)) continue;
    const label = LABEL_SUB_PERAN[k];
    if (!subPeran.includes(label)) subPeran.push(label);
  }
  return { email, subPeran, aplikasi: aplikasiDariKode(apps) };
}
