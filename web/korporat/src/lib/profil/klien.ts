import { RC, bacaData, bacaGalat, createKorporatClient, pesanPerIsian, type KorporatComponents } from "@rs/api-client";
import { BASIS_BFF, KODE_CSRF_DITOLAK, galat, type Gagal, type Hasil, type OpsiKlien } from "../hr/klien.ts";

type S = KorporatComponents["schemas"];

/** Profil perusahaan pemanggil, hanya baca (`GET /v1/corporate/company-profile`, CR-054 paket 1). */
export type ProfilPerusahaan = S["CorporateCompanyProfileDto"];
export type DokumenProfil = S["CorporateCompanyProfileDocumentDto"];
export type AsalPendaftaran = S["CorporateCompanyOriginDto"];
/** Ubah alamat/telepon kantor oleh Super Admin HR (CR-054 paket 2). Field yang tidak dikirim tidak diubah. */
export type UbahKontak = S["CorporateCompanyContactRequest"];
export type KontakKantor = S["CorporateCompanyContactDto"];
/** Pengajuan perubahan nama badan usaha, NIB, dan/atau NPWP (CR-054 paket 2 Bagian B). */
export type PengajuanDataLegal = S["CorporateLegalChangeDto"];
export type JenisDokumenPengajuan = S["DocumentKindDto"];
/** Isian pengajuan: field yang tidak dikirim tidak diubah. Dokumen dipilih di peramban lalu diunggah saat dikirim. */
export interface IsiPengajuan {
  readonly legal_name?: string;
  readonly nib?: string;
  readonly npwp?: string;
  readonly dokumen: readonly { readonly jenis: JenisDokumenPengajuan; readonly berkas: File }[];
}
/** Galat pengajuan: seperti [`Gagal`] ditambah pesan per field dari 422 (`errors[]`). */
export interface GagalPengajuan extends Gagal {
  readonly isian: Readonly<Record<string, string>>;
}
export type HasilPengajuan = { readonly ok: true; readonly data: PengajuanDataLegal } | GagalPengajuan;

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

/** Teks galat pengajuan perubahan data legal (kode 409 dan status khusus layar ini). */
export function galatPengajuan(status: number, badan: unknown): GagalPengajuan {
  const g = galat(status, badan);
  const isian = pesanPerIsian(bacaGalat(badan));
  const noChange = bacaGalat(badan).errors.some((e) => e.code === "no_change");
  let pesan = g.pesan;
  if (status === 409 && g.kode === RC.pengajuanDataLegalTerbuka) {
    pesan = "Masih ada pengajuan perubahan data yang sedang diperiksa. Tunggu keputusannya sebelum mengajukan lagi.";
  } else if (status === 422) {
    pesan = noChange
      ? "Data yang Anda isi sama dengan data tersimpan. Ubah minimal satu: nama badan usaha, NIB, atau NPWP."
      : "Periksa isian dan dokumen pendukung.";
  } else if (status === 403 && g.kode !== KODE_CSRF_DITOLAK) {
    pesan = "Hanya Super Admin HR perusahaan Aktif yang dapat mengajukan perubahan data perusahaan.";
  } else if (status === 404) {
    pesan = "Waktu unggah habis atau berkas tidak ditemukan. Pilih berkas lalu kirim lagi.";
  } else if (status === 413) {
    pesan = "Ukuran berkas melebihi batas. Foto JPG atau PNG paling besar 5 MiB, PDF paling besar 10 MiB.";
  } else if (status === 415) {
    pesan = "Berkas tidak dapat diterima. Unggah hasil pindaian atau foto dokumen dalam format JPG atau PNG.";
  } else if (status === 429) {
    pesan = "Terlalu banyak unggahan dalam waktu singkat. Coba lagi beberapa saat lagi; isian Anda masih ada.";
  }
  return { ...g, pesan, isian };
}

export type { Gagal, Hasil };

export interface KlienProfil {
  profil(): Promise<Hasil<ProfilPerusahaan>>;
  ubahKontak(isi: UbahKontak): Promise<Hasil<KontakKantor>>;
  /** Unggah setiap dokumen (slot lalu langsung ke object storage), lalu kirim pengajuan. */
  ajukanPerubahan(isi: IsiPengajuan): Promise<HasilPengajuan>;
}

export interface OpsiKlienProfil extends OpsiKlien {
  /** Fetch ke URL bertanda tangan object storage (bukan BFF). */
  readonly fetchUnggah?: typeof fetch;
  /** Batas unggah langsung (KU-02: 60 detik). */
  readonly batasUnggahMs?: number;
}

const gagalTerhubung = (): GagalPengajuan => ({
  ok: false,
  status: 0,
  kode: null,
  pesan: "Gagal terhubung. Periksa koneksi Anda lalu coba lagi.",
  isian: {},
});

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienProfil(csrfToken: string, opsi: OpsiKlienProfil = {}): KlienProfil {
  const fetchBff = opsi.fetch;
  const fetchUnggah: typeof fetch = opsi.fetchUnggah ?? ((...a) => fetch(...a));
  const batasUnggah = opsi.batasUnggahMs ?? 60_000;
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
    ajukanPerubahan: async (isi) => {
      const dokumen: { document_kind: JenisDokumenPengajuan; upload_slot_id: string }[] = [];
      try {
        for (const d of isi.dokumen) {
          const r = await c.POST("/v1/corporate/company-profile/legal-change-upload-slots", {
            body: { content_type: d.berkas.type, size_bytes: d.berkas.size },
          });
          if (!r.response.ok) return galatPengajuan(r.response.status, r.error);
          const s = bacaData(r.data) as S["CorporateUploadSlotDto"];
          // URL bertanda tangan adalah rahasia berumur pendek: tidak dicatat dan tidak ditampilkan.
          const sinyal = AbortSignal.timeout(batasUnggah);
          let res: Response;
          if (s.method === "post") {
            const f = new FormData();
            for (const p of s.fields) f.append(p.name, p.value);
            f.append("file", d.berkas);
            res = await fetchUnggah(s.url, { method: "POST", body: f, credentials: "omit", referrerPolicy: "no-referrer", signal: sinyal });
          } else {
            const h = new Headers();
            for (const p of s.headers) h.set(p.name, p.value);
            res = await fetchUnggah(s.url, { method: "PUT", body: d.berkas, headers: h, credentials: "omit", referrerPolicy: "no-referrer", signal: sinyal });
          }
          // Status 0, bukan status object storage: 401/403 dari storage bukan sesi berakhir atau akses ditolak.
          if (!res.ok) return { ok: false, status: 0, kode: null, pesan: "Berkas gagal diunggah. Pilih berkas lalu kirim lagi.", isian: {} };
          dokumen.push({ document_kind: d.jenis, upload_slot_id: s.upload_slot_id });
        }
        const r = await c.POST("/v1/corporate/company-profile/legal-change-requests", {
          body: {
            ...(isi.legal_name === undefined ? {} : { legal_name: isi.legal_name }),
            ...(isi.nib === undefined ? {} : { nib: isi.nib }),
            ...(isi.npwp === undefined ? {} : { npwp: isi.npwp }),
            documents: dokumen,
          },
        });
        if (!r.response.ok) return galatPengajuan(r.response.status, r.error);
        return { ok: true, data: bacaData(r.data) as PengajuanDataLegal };
      } catch {
        return gagalTerhubung();
      }
    },
  };
}
