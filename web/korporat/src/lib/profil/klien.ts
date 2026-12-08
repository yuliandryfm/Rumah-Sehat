import { bacaData, createKorporatClient, type KorporatComponents } from "@rs/api-client";
import { BASIS_BFF, galat, type Gagal, type Hasil, type OpsiKlien } from "../hr/klien.ts";

type S = KorporatComponents["schemas"];

/** Profil perusahaan pemanggil, hanya baca (`GET /v1/corporate/company-profile`, CR-054 paket 1). */
export type ProfilPerusahaan = S["CorporateCompanyProfileDto"];
export type DokumenProfil = S["CorporateCompanyProfileDocumentDto"];
export type AsalPendaftaran = S["CorporateCompanyOriginDto"];

export type { Gagal, Hasil };

export interface KlienProfil {
  profil(): Promise<Hasil<ProfilPerusahaan>>;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienProfil(csrfToken: string, opsi: OpsiKlien = {}): KlienProfil {
  const fetchBff = opsi.fetch;
  const c = createKorporatClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  return {
    profil: async () => {
      try {
        const r = await c.GET("/v1/corporate/company-profile");
        if (!r.response.ok) return galat(r.response.status, r.error);
        return { ok: true, data: bacaData(r.data) as ProfilPerusahaan };
      } catch {
        return galat(503, null);
      }
    },
  };
}
