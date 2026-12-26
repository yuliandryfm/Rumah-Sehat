import { createKorporatClient, bacaItems, type KorporatComponents } from "@rs/api-client";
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
  /** Katalog paket untuk perusahaan sesi (harga satu angka per peserta (KEPUTUSAN-736), dihitung server; tanpa margin). */
  daftar(): Promise<Hasil<readonly ButirKatalog[]>>;
  /**
   * Isi gambar paket dari `image_url` butir katalog (KEPUTUSAN-1471), dibaca lewat BFF bertoken CSRF karena `<img>` tidak
   * dapat mengirim header itu. Hanya path `/v1/corporate/service-type-images/<uuid>` yang diterima.
   */
  gambar(imageUrl: string): Promise<Hasil<Blob>>;
}

/** Path gambar paket yang sah dari API (`CatalogItemDto.image_url`); selain ini tidak pernah diminta. */
const JALUR_GAMBAR = /^\/v1\/corporate\/service-type-images\/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const JENIS_GAMBAR = ["image/jpeg", "image/png"] as const;

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienKatalog(csrfToken: string, opsi: OpsiKlien = {}): KlienKatalog {
  const fetchBff = opsi.fetch;
  const basis = opsi.basis ?? BASIS_BFF;
  const c = createKorporatClient({
    baseUrl: basis,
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
      return { ok: true, data: bacaItems(r.data) as readonly ButirKatalog[] };
    },
    gambar: async (imageUrl) => {
      if (!JALUR_GAMBAR.test(imageUrl)) return galat(404, null);
      const f = fetchBff ?? fetch;
      let r: Response;
      try {
        r = await f(
          new Request(new URL(`${basis}${imageUrl}`, location.origin), {
            headers: { "x-csrf-token": csrfToken, accept: "image/png, image/jpeg" },
          }),
        );
      } catch {
        return galat(503, null);
      }
      if (!r.ok) return galat(r.status, await r.json().catch(() => null));
      const jenis = r.headers.get("content-type") ?? "";
      if (!JENIS_GAMBAR.some((j) => jenis.startsWith(j))) return galat(502, null);
      return { ok: true, data: await r.blob() };
    },
  };
}
