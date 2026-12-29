import { RC, bacaData, bacaGalat, bacaHalaman, bacaItems, createBackofficeClient, type BackofficeComponents } from "@rs/api-client";
import { BASIS_BFF } from "../verifikasi/klien.ts";
import type { IsianAfiliasi, Profesi, StatusNakes } from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

type S = BackofficeComponents["schemas"];

export type ItemAntreanNakes = S["HwQueueItemDto"];
export type DetailNakes = S["HwApplicationDetailDto"];
export type DokumenNakes = S["HwLicenseDto"];
export type AlasanNakes = S["HwReasonDto"];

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

/** Kode keputusan US-203 (docs/05-response-codes.md). */
export const KODE = {
  afiliasiBelum: RC.nakesAfiliasiBelumDicatat,
  izinBerakhir: RC.nakesIzinBerakhir,
  berkasBelumLengkap: RC.nakesBerkasBelumLengkap,
  sudahDiputuskan: RC.nakesSudahDiputuskan,
  pengajuanBerubah: RC.nakesPengajuanBerubah,
} as const;

/** Teks per kode (docs/05-response-codes.md), dipilih dari kode, bukan dari isi respons mentah. */
const PESAN_KODE: Record<string, string> = {
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
  [KODE.afiliasiBelum]: "Catat konfirmasi afiliasi dari klinik sebelum menyetujui.",
  [KODE.izinBerakhir]: "STR atau SIP sudah berakhir. Pengajuan tidak dapat disetujui.",
  [KODE.berkasBelumLengkap]: "Berkas STR dan SIP belum lengkap. Pengajuan tidak dapat disetujui.",
  [KODE.sudahDiputuskan]: "Pengajuan ini sudah diputuskan. Muat ulang halaman untuk melihat keputusan terbaru.",
  [KODE.pengajuanBerubah]: "Dokumen pengajuan berubah sejak Anda membukanya. Muat ulang lalu periksa kembali.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Menu ini hanya untuk Verifikator.",
  404: "Pengajuan atau berkas tidak ditemukan.",
  422: "Isian tidak valid. Periksa isian yang ditandai.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Galat dari respons API (ADR-034). Isi galat mentah tidak pernah ditampilkan atau dicatat; pesan isian dari server. */
export function galatNakes(status: number, badan: unknown): Gagal {
  const g = bacaGalat(badan);
  const pesan = (g.kode === null ? undefined : PESAN_KODE[g.kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode: g.kode, pesan, isian: g.errors };
}

export interface FilterAntrean {
  readonly status: StatusNakes;
  readonly profesi: Profesi | null;
  readonly cursor: string | null;
}

export interface HalamanAntrean {
  readonly items: readonly ItemAntreanNakes[];
  readonly nextCursor: string | null;
}

export interface KlienVerifikasiNakes {
  antrean(f: FilterAntrean): Promise<Hasil<HalamanAntrean>>;
  detail(id: string): Promise<Hasil<DetailNakes>>;
  alasan(): Promise<Hasil<readonly AlasanNakes[]>>;
  bukaDokumen(licenseId: string): Promise<Hasil<{ readonly url: string }>>;
  catatAfiliasi(id: string, isi: IsianAfiliasi): Promise<Hasil<unknown>>;
  setujui(id: string, versi: string): Promise<Hasil<unknown>>;
  tolak(id: string, kodeAlasan: string, versi: string): Promise<Hasil<unknown>>;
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
export function buatKlienVerifikasiNakes(csrfToken: string, opsi: OpsiKlien = {}): KlienVerifikasiNakes {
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
      return galatNakes(503, null);
    }
    if (!r.response.ok) return galatNakes(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  const jalur = (id: string) => ({ params: { path: { health_worker_id: id } } });
  return {
    antrean: (f) =>
      kerjakan(
        c.GET("/backoffice/v1/health-worker-verifications", {
          params: {
            query: {
              status: f.status,
              ...(f.profesi === null ? {} : { profession: f.profesi }),
              ...(f.cursor === null ? {} : { cursor: f.cursor }),
            },
          },
        }),
        (r) => {
          const h = bacaHalaman<ItemAntreanNakes>(r.data);
          return { items: h.items, nextCursor: h.hasMore ? h.nextCursor : null };
        },
      ),
    detail: (id) => kerjakan(c.GET("/backoffice/v1/health-worker-verifications/{health_worker_id}", jalur(id)), (r) => bacaData(r.data) as DetailNakes),
    alasan: () => kerjakan(c.GET("/backoffice/v1/health-worker-verification-reasons"), (r) => bacaItems(r.data) as readonly AlasanNakes[]),
    bukaDokumen: (id) =>
      kerjakan(
        c.POST("/backoffice/v1/health-worker-licenses/{license_id}/document-download-url", { params: { path: { license_id: id } } }),
        (r) => ({ url: (bacaData(r.data) as S["HwLicenseDocumentUrlDto"]).url }),
      ),
    catatAfiliasi: (id, isi) =>
      kerjakan(
        c.POST("/backoffice/v1/health-worker-verifications/{health_worker_id}/affiliation-confirmation", {
          ...jalur(id),
          body: {
            confirmed_on: isi.confirmed_on,
            confirmation_method: isi.confirmation_method.trim(),
            clinic_officer_name: isi.clinic_officer_name.trim(),
          },
        }),
        (r) => bacaData(r.data),
      ),
    setujui: (id, versi) =>
      kerjakan(
        c.POST("/backoffice/v1/health-worker-verifications/{health_worker_id}/approve", { ...jalur(id), body: { documents_version: versi } }),
        (r) => bacaData(r.data),
      ),
    tolak: (id, kodeAlasan, versi) =>
      kerjakan(
        c.POST("/backoffice/v1/health-worker-verifications/{health_worker_id}/reject", {
          ...jalur(id),
          body: { reason_code: kodeAlasan, documents_version: versi },
        }),
        (r) => bacaData(r.data),
      ),
  };
}
