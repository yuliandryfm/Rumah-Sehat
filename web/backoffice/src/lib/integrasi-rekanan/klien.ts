import { RC, bacaData, bacaGalat, createBackofficeClient, type BackofficeComponents } from "@rs/api-client";
import { BASIS_BFF } from "../verifikasi/klien.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

type S = BackofficeComponents["schemas"];

export type Pemantauan = S["PartnerIntegrationOverviewDto"];
export type RingkasanIntegrasi = S["PartnerIntegrationSummaryDto"];
export type DetailIntegrasi = S["PartnerIntegrationDetailDto"];
export type GalatIntegrasi = S["PartnerIntegrationErrorDto"];
/** Status yang dapat dipilih admin (Uji, Aktif, Nonaktif). */
export type StatusPilihan = S["PartnerIntegrationStatusDto"];

export interface GalatIsian {
  readonly field: string;
  readonly message: string;
}

export interface Gagal {
  readonly ok: false;
  readonly status: number;
  readonly kode: string | null;
  readonly pesan: string;
  readonly isian: readonly GalatIsian[];
}
export type Hasil<T> = { readonly ok: true; readonly data: T } | Gagal;

/** Teks per kode (docs/05-response-codes.md), dipilih dari kode, bukan dari isi respons mentah. */
const PESAN_KODE: Record<string, string> = {
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
  [RC.konflikStatus]: "Status integrasi sudah berubah sejak halaman dibuka. Status terbaru sudah dimuat; periksa lalu ulangi bila masih perlu.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Menu ini hanya untuk Super Admin dan Verifikator.",
  404: "Rekanan tidak ditemukan.",
  422: "Isian tidak valid. Periksa isian yang ditandai.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Galat dari respons API (ADR-034). Isi galat mentah tidak pernah ditampilkan atau dicatat; pesan isian dari server. */
export function galatIntegrasi(status: number, badan: unknown): Gagal {
  const g = bacaGalat(badan);
  const pesan = (g.kode === null ? undefined : PESAN_KODE[g.kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode: g.kode, pesan, isian: g.errors };
}

export interface KlienIntegrasi {
  /** Semua rekanan dengan status, sinkron terakhir berhasil, galat 24 jam, dan KPI-03/KPI-04 (US-1405 AC1, AC3). */
  daftar(): Promise<Hasil<Pemantauan>>;
  /** Detail satu rekanan dengan 20 galat terbaru. */
  detail(partnerId: string): Promise<Hasil<DetailIntegrasi>>;
  /** Ubah status dengan alasan; `dilihat` = status saat admin memutuskan (berbeda = 409 3005 tanpa efek). */
  ubahStatus(partnerId: string, status: StatusPilihan, dilihat: StatusPilihan, alasan: string): Promise<Hasil<DetailIntegrasi>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

export interface OpsiKlien {
  readonly basis?: string;
  readonly fetch?: typeof fetch;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienIntegrasi(csrfToken: string, opsi: OpsiKlien = {}): KlienIntegrasi {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(p: Promise<Respons>, ambil: (r: Respons) => T): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galatIntegrasi(503, null);
    }
    if (!r.response.ok) return galatIntegrasi(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  const rekanan = (id: string) => ({ params: { path: { partner_id: id } } });
  return {
    daftar: () => kerjakan(c.GET("/backoffice/v1/partner-integrations"), (r) => bacaData(r.data) as Pemantauan),
    detail: (id) => kerjakan(c.GET("/backoffice/v1/partner-integrations/{partner_id}", rekanan(id)), (r) => bacaData(r.data) as DetailIntegrasi),
    ubahStatus: (id, status, dilihat, alasan) =>
      kerjakan(
        c.PUT("/backoffice/v1/partner-integrations/{partner_id}/status", {
          ...rekanan(id),
          body: { status, expected_status: dilihat, reason: alasan },
        }),
        (r) => bacaData(r.data) as DetailIntegrasi,
      ),
  };
}
