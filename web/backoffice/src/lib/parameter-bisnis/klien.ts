import { RC, bacaDaftar, bacaData, bacaGalat, createBackofficeClient, type BackofficeComponents } from "@rs/api-client";
import { BASIS_BFF } from "../verifikasi/klien.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

type S = BackofficeComponents["schemas"];

export type ParameterBisnis = S["BusinessParameterDto"];
export type NilaiParameter = S["ParameterValueDto"];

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
  [RC.konflikStatus]: "Sudah ada nilai lain pada waktu berlaku yang sama, atau nilai ini sudah berlaku. Muat ulang halaman.",
  [RC.tidakDitemukan]: "Nilai terjadwal ini sudah dibatalkan atau tidak ada lagi. Muat ulang halaman.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Menu ini hanya untuk sub-peran Super Admin.",
  404: "Data tidak ditemukan.",
  422: "Isian tidak valid. Periksa isian yang ditandai.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Galat dari respons API (ADR-034). Isi galat mentah tidak pernah ditampilkan atau dicatat; pesan isian dari server. */
export function galatParameter(status: number, badan: unknown): Gagal {
  const g = bacaGalat(badan);
  const pesan = (g.kode === null ? undefined : PESAN_KODE[g.kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode: g.kode, pesan, isian: g.errors };
}

export interface KlienParameterBisnis {
  daftar(): Promise<Hasil<readonly ParameterBisnis[]>>;
  /** Nilai baru; `berlakuMulai` ISO dengan offset atau `null` = segera (US-812 AC1). */
  simpan(kode: string, lingkup: string, nilai: number, berlakuMulai: string | null): Promise<Hasil<unknown>>;
  /** Batalkan nilai terjadwal yang belum berlaku. */
  batalkan(id: string, alasan: string): Promise<Hasil<unknown>>;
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
export function buatKlienParameterBisnis(csrfToken: string, opsi: OpsiKlien = {}): KlienParameterBisnis {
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
      return galatParameter(503, null);
    }
    if (!r.response.ok) return galatParameter(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  return {
    daftar: () => kerjakan(c.GET("/backoffice/v1/business-parameters"), (r) => (bacaDaftar(r.data) ?? []) as readonly ParameterBisnis[]),
    simpan: (kode, lingkup, nilai, b) =>
      kerjakan(
        c.POST("/backoffice/v1/business-parameters", {
          body: { param_code: kode, scope_key: lingkup, value: nilai, ...(b === null ? {} : { effective_from: b }) },
        }),
        (r) => bacaData(r.data),
      ),
    batalkan: (id, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/business-parameters/{business_parameter_id}/cancel", {
          params: { path: { business_parameter_id: id } },
          body: { reason: alasan },
        }),
        (r) => bacaData(r.data),
      ),
  };
}
