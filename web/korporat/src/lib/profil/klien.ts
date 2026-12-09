import { bacaData, createKorporatClient, type KorporatComponents } from "@rs/api-client";
import { BASIS_BFF, KODE_CSRF_DITOLAK, galat, type Gagal, type Hasil, type OpsiKlien } from "../hr/klien.ts";

type S = KorporatComponents["schemas"];

/** Profil perusahaan pemanggil, hanya baca (`GET /v1/corporate/company-profile`, CR-054 paket 1). */
export type ProfilPerusahaan = S["CorporateCompanyProfileDto"];
export type DokumenProfil = S["CorporateCompanyProfileDocumentDto"];
export type AsalPendaftaran = S["CorporateCompanyOriginDto"];
/** Ubah alamat/telepon kantor oleh Super Admin HR (CR-054 paket 2). Field yang tidak dikirim tidak diubah. */
export type UbahKontak = S["CorporateCompanyContactRequest"];
export type KontakKantor = S["CorporateCompanyContactDto"];

/** Teks galat ubah kontak: pesan umum klien HR (`galat`) tidak cocok untuk 403/422 di sini. */
export function galatKontak(status: number, badan: unknown): Gagal {
  const g = galat(status, badan);
  if (status === 422) {
    return { ...g, pesan: "Periksa isian: alamat kantor 1-500 karakter, telepon kantor 1-32 karakter, dan minimal satu berubah." };
  }
  if (status === 403 && g.kode !== KODE_CSRF_DITOLAK) {
    return { ...g, pesan: "Hanya Super Admin HR perusahaan Aktif yang dapat mengubah kontak kantor." };
  }
  return g;
}

export type { Gagal, Hasil };

export interface KlienProfil {
  profil(): Promise<Hasil<ProfilPerusahaan>>;
  ubahKontak(isi: UbahKontak): Promise<Hasil<KontakKantor>>;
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
    ubahKontak: async (isi) => {
      try {
        const r = await c.PATCH("/v1/corporate/company-profile/contact", { body: isi });
        if (!r.response.ok) return galatKontak(r.response.status, r.error);
        return { ok: true, data: bacaData(r.data) as KontakKantor };
      } catch {
        return galat(503, null);
      }
    },
  };
}
