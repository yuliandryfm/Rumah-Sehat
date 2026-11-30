import { createBackofficeClient } from "@rs/api-client";
import { BASIS_BFF, type Gagal, type Hasil, type OpsiKlien } from "../verifikasi/klien.ts";
import type { AkunAdmin, KodeSubPeran } from "./model.ts";

export type { Gagal, Hasil };

/** Kode 403 BFF untuk penolakan CSRF/Origin (`web/packages/bff-auth/src/http.ts`): bukan soal sub-peran. */
export const KODE_CSRF_DITOLAK = "4030101";

/** Teks per `response_code` 409 (docs/05-response-codes.md §6 modul 01; US-208 AC2, AC3, AC7). */
const PESAN_KODE: Record<string, string> = {
  "4090101": "Anda tidak dapat mengubah sub-peran akun Anda sendiri.",
  "4090102": "Super Admin aktif terakhir tidak dapat dicabut.",
  "4090103": "Auditor aktif terakhir tidak dapat dicabut.",
  "4090001": "Akun ini sudah nonaktif, sub-perannya tidak dapat diubah.",
  [KODE_CSRF_DITOLAK]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
};

const PESAN_STATUS: Record<number, string> = {
  401: "Sesi Anda berakhir. Masuk lagi untuk melanjutkan.",
  403: "Akun Anda bukan Super Admin, jadi tidak dapat mengelola akun admin.",
  404: "Akun admin tidak ditemukan.",
  422: "Isian tidak valid. Periksa sub-peran dan NIK staf lalu coba lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/**
 * Galat dari envelope RFC 9457 (ADR-023). Teks dipilih dari kode dan status, bukan dari isi respons mentah, dan
 * isi galat tidak pernah dicatat ke console (permintaan memuat NIK staf).
 */
export function galatAdmin(status: number, badan: unknown): Gagal {
  const b = (typeof badan === "object" && badan !== null ? badan : {}) as { response_code?: unknown };
  const kode = typeof b.response_code === "string" ? b.response_code : null;
  const pesan = (kode === null ? undefined : PESAN_KODE[kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode, pesan };
}

export interface PerubahanSubPeran {
  readonly granted: readonly KodeSubPeran[];
  readonly revoked: readonly KodeSubPeran[];
}

export interface KlienAdmin {
  daftar(): Promise<Hasil<readonly AkunAdmin[]>>;
  /** Mengganti seluruh sub-peran akun; `nikStaf` hanya dikirim bila Verifikator baru diberikan. */
  ubahSubPeran(id: string, subPeran: readonly KodeSubPeran[], nikStaf?: string): Promise<Hasil<PerubahanSubPeran>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienAdmin(csrfToken: string, opsi: OpsiKlien = {}): KlienAdmin {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(p: Promise<Respons>): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galatAdmin(503, null);
    }
    if (!r.response.ok) return galatAdmin(r.response.status, r.error);
    const amplop = (typeof r.data === "object" && r.data !== null ? r.data : {}) as { data?: unknown };
    return { ok: true, data: amplop.data as T };
  };
  return {
    daftar: () => kerjakan<readonly AkunAdmin[]>(c.GET("/backoffice/v1/admin-accounts")),
    ubahSubPeran: (id, subPeran, nikStaf) =>
      kerjakan<PerubahanSubPeran>(
        c.PUT("/backoffice/v1/admin-accounts/{account_id}/sub-roles", {
          params: { path: { account_id: id } },
          body: { sub_roles: [...subPeran], ...(nikStaf === undefined ? {} : { staff_nik: nikStaf }) },
        }),
      ),
  };
}
