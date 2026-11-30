import { createKorporatClient, type KorporatComponents } from "@rs/api-client";
import { BASIS_BFF, galat, type Gagal, type Hasil, type OpsiKlien } from "../hr/klien.ts";

type S = KorporatComponents["schemas"];

export type ButirKatalog = S["CatalogItemDto"];
export type JenisPaket = ButirKatalog["package_kind"];

export type { Gagal, Hasil };

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

export interface KlienKatalog {
  /** Katalog paket untuk perusahaan sesi (harga satu angka per paket (KEPUTUSAN-575), dihitung server; tanpa margin). */
  daftar(): Promise<Hasil<readonly ButirKatalog[]>>;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienKatalog(csrfToken: string, opsi: OpsiKlien = {}): KlienKatalog {
  const fetchBff = opsi.fetch;
  const c = createKorporatClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  return {
    daftar: async () => {
      let r: Respons;
      try {
        r = await c.GET("/v1/corporate/catalog");
      } catch {
        return galat(503, null);
      }
      if (!r.response.ok) return galat(r.response.status, r.error);
      const amplop = (typeof r.data === "object" && r.data !== null ? r.data : {}) as { data?: unknown };
      return { ok: true, data: Array.isArray(amplop.data) ? (amplop.data as ButirKatalog[]) : [] };
    },
  };
}
