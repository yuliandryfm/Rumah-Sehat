import { createBackofficeClient, RC, bacaData, bacaItems, type BackofficeComponents } from "@rs/api-client";
import { galat, BASIS_BFF, type Gagal, type Hasil, type OpsiKlien } from "../verifikasi/klien.ts";
import type { JenisLayanan, JenisPaket, LayananRekanan, PerlakuanPpn, RekananPilihan } from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

export type { Gagal, Hasil };

type S = BackofficeComponents["schemas"];

/** Kode 403 BFF untuk penolakan CSRF/Origin (`web/packages/bff-auth/src/http.ts`): bukan soal sub-peran. */
export const KODE_CSRF_DITOLAK = RC.csrfDitolak;
/** 403 dari middleware: hanya Super Admin yang menulis master (KEPUTUSAN-577). */
export const PESAN_MASTER_HANYA_SUPER_ADMIN =
  "Hanya Super Admin yang dapat menambah, mengubah, atau menghapus jenis layanan.";
/** 403 dari middleware: tanda PPN hanya diatur Keuangan, Super Admin pun ditolak (KEPUTUSAN-674, KEPUTUSAN-1141). */
export const PESAN_PPN_HANYA_KEUANGAN = "Hanya Keuangan yang dapat mengubah tanda PPN jenis layanan.";
/** 404 tanda PPN: jenis layanan sudah dihapus orang lain sejak daftar dimuat. */
export const PESAN_PPN_TIDAK_ADA = "Jenis layanan ini tidak ditemukan atau sudah dihapus. Muat ulang halaman.";
/** 409: kode jenis layanan sudah dipakai. */
export const KODE_KODE_DIPAKAI = RC.kodeLayananDipakai;
/** 409: harga berubah bersamaan dengan permintaan lain. */
export const KODE_HARGA_BERUBAH = RC.hargaBerubah;
/** 409: jenis layanan masih dipilih rekanan, tidak dapat dihapus. */
export const KODE_JENIS_MASIH_DIPILIH = RC.layananMasihDipilih;

const PESAN_KODE: Record<string, string> = {
  [KODE_CSRF_DITOLAK]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
  [KODE_KODE_DIPAKAI]: "Kode jenis layanan sudah dipakai jenis layanan lain. Pakai kode yang berbeda.",
  [KODE_HARGA_BERUBAH]: "Harga untuk layanan ini baru saja berubah oleh permintaan lain. Muat ulang lalu ulangi.",
  [KODE_JENIS_MASIH_DIPILIH]: "Jenis layanan ini masih dipilih rekanan. Cabut pilihan layanan di rekanan lebih dulu, lalu hapus.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Hanya Super Admin yang dapat mengelola layanan dan harga rekanan.",
  404: "Rekanan atau jenis layanan tidak ditemukan. Muat ulang halaman.",
  422: "Isian tidak valid. Periksa isian lalu coba lagi.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Teks dipilih dari kode, bukan dari isi respons mentah. */
export function galatKatalog(status: number, badan: unknown): Gagal {
  const dasar = galat(status, badan);
  const pesan = (dasar.kode === null ? undefined : PESAN_KODE[dasar.kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ...dasar, pesan };
}

export interface IsianJenisLayanan {
  readonly name: string;
  readonly description: string;
  readonly package_kind: JenisPaket | null;
}

/** Jenis gambar paket yang diterima (KEPUTUSAN-1471): JPG/PNG paling besar 5 MiB (NFR-SEC-08), diperiksa ulang server. */
export const JENIS_GAMBAR = ["image/jpeg", "image/png"] as const;
export const BATAS_GAMBAR = 5 * 1024 * 1024;

/** Pemeriksaan awal di peramban supaya Super Admin langsung tahu; server tetap memeriksa isi berkas. */
export function periksaGambar(berkas: { readonly type: string; readonly size: number }): string | null {
  if (!(JENIS_GAMBAR as readonly string[]).includes(berkas.type)) return "Pilih gambar JPG atau PNG.";
  if (berkas.size > BATAS_GAMBAR) return "Gambar paling besar 5 MB. Perkecil gambar lalu pilih lagi.";
  if (berkas.size === 0) return "Berkas kosong. Pilih gambar lain.";
  return null;
}

const PESAN_GAMBAR: Record<number, string> = {
  403: "Hanya Super Admin yang dapat mengunggah atau melepas gambar paket.",
  404: "Jenis layanan tidak ditemukan atau sudah dihapus, atau unggahan kedaluwarsa. Muat ulang lalu ulangi.",
  413: "Gambar paling besar 5 MB. Perkecil gambar lalu pilih lagi.",
  415: "Berkas bukan gambar JPG atau PNG yang sah. Pilih gambar lain.",
  429: "Terlalu banyak unggahan dalam satu jam. Coba lagi nanti.",
};

export interface KlienKatalog {
  daftarJenis(): Promise<Hasil<readonly JenisLayanan[]>>;
  buatJenis(kode: string, isian: IsianJenisLayanan): Promise<Hasil<JenisLayanan>>;
  ubahJenis(id: string, isian: IsianJenisLayanan): Promise<Hasil<JenisLayanan>>;
  hapusJenis(id: string, alasan: string): Promise<Hasil<{ removed: boolean }>>;
  /** Menandai jenis layanan kena atau bebas PPN (hanya Keuangan; TD-341). Kembali ke "belum ditandai" tidak disediakan API. */
  aturPpn(id: string, perlakuan: PerlakuanPpn): Promise<Hasil<JenisLayanan>>;
  daftarRekanan(): Promise<Hasil<readonly RekananPilihan[]>>;
  layananRekanan(partnerId: string): Promise<Hasil<readonly LayananRekanan[]>>;
  /** Memilih jenis layanan dan mengisi harga rekanan per peserta (Rupiah bulat, KEPUTUSAN-736) beserta peserta minimum dan maksimum; berlaku segera. */
  isiLayanan(
    partnerId: string,
    jenisId: string,
    hargaIdr: number,
    pesertaMin: number,
    pesertaMaks: number,
    onsite: boolean,
  ): Promise<Hasil<LayananRekanan>>;
  cabutLayanan(partnerId: string, jenisId: string, alasan: string): Promise<Hasil<{ removed: boolean }>>;
  /** Mengunggah gambar paket jenis layanan (slot bertanda tangan, unggah langsung ke object storage, pasang; KEPUTUSAN-1471). */
  unggahGambar(id: string, berkas: File): Promise<Hasil<JenisLayanan>>;
  /** Melepas gambar paket: kartu katalog kembali memakai ilustrasi bawaan. */
  lepasGambar(id: string): Promise<Hasil<JenisLayanan>>;
  /** Isi gambar paket yang sedang dipakai (untuk pratinjau). */
  bacaGambar(id: string): Promise<Hasil<Blob>>;
}

export interface OpsiKlienKatalog extends OpsiKlien {
  /** Hanya untuk test: unggah ke URL bertanda tangan object storage. */
  readonly fetchUnggah?: typeof fetch;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienKatalog(csrfToken: string, opsi: OpsiKlienKatalog = {}): KlienKatalog {
  const fetchBff = opsi.fetch;
  const fetchUnggah: typeof fetch = opsi.fetchUnggah ?? ((...a) => fetch(...a));
  const basis = opsi.basis ?? BASIS_BFF;
  const c = createBackofficeClient({
    baseUrl: basis,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(p: Promise<Respons>, ambil: (data: unknown, r: Respons) => T): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galatKatalog(503, null);
    }
    if (!r.response.ok) return galatKatalog(r.response.status, r.error);
    return { ok: true, data: ambil(bacaData(r.data), r) };
  };
  const isian = (i: IsianJenisLayanan) => ({
    name: i.name.trim(),
    description: i.description.trim() === "" ? null : i.description.trim(),
    package_kind: i.package_kind,
  });
  const jalur = (partnerId: string, jenisId: string) => ({
    params: { path: { partner_id: partnerId, service_type_id: jenisId } },
  });
  return {
    daftarJenis: () => kerjakan(c.GET("/backoffice/v1/service-types"), (_d, r) => bacaItems(r.data) as readonly JenisLayanan[]),
    buatJenis: (kode, i) =>
      kerjakan(c.POST("/backoffice/v1/service-types", { body: { code: kode.trim(), ...isian(i) } }), (d) => d as JenisLayanan),
    ubahJenis: (id, i) =>
      kerjakan(
        c.PUT("/backoffice/v1/service-types/{service_type_id}", { params: { path: { service_type_id: id } }, body: isian(i) }),
        (d) => d as JenisLayanan,
      ),
    hapusJenis: (id, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/service-types/{service_type_id}/delete", {
          params: { path: { service_type_id: id } },
          body: { delete_reason: alasan.trim() },
        }),
        (d) => d as { removed: boolean },
      ),
    aturPpn: async (id, perlakuan) => {
      const h = await kerjakan(
        c.PUT("/backoffice/v1/service-types/{service_type_id}/tax-treatment", {
          params: { path: { service_type_id: id } },
          body: { tax_treatment: perlakuan },
        }),
        (d) => d as JenisLayanan,
      );
      if (h.ok) return h;
      // Pesan khusus tanda PPN; CSRF dan kode lain tetap memakai pesan umum `galatKatalog`.
      if (h.status === 403 && h.kode !== KODE_CSRF_DITOLAK) return { ...h, pesan: PESAN_PPN_HANYA_KEUANGAN };
      if (h.status === 404) return { ...h, pesan: PESAN_PPN_TIDAK_ADA };
      return h;
    },
    daftarRekanan: () => kerjakan(c.GET("/backoffice/v1/partners"), (_d, r) => bacaItems(r.data) as readonly RekananPilihan[]),
    layananRekanan: (partnerId) =>
      kerjakan(
        c.GET("/backoffice/v1/partners/{partner_id}/services", { params: { path: { partner_id: partnerId } } }),
        (_d, r) => bacaItems(r.data) as readonly LayananRekanan[],
      ),
    isiLayanan: (partnerId, jenisId, hargaIdr, pesertaMin, pesertaMaks, onsite) =>
      kerjakan(
        c.PUT("/backoffice/v1/partners/{partner_id}/services/{service_type_id}", {
          ...jalur(partnerId, jenisId),
          body: { price_idr: hargaIdr, min_participants: pesertaMin, max_participants: pesertaMaks, onsite_available: onsite },
        }),
        (d) => d as LayananRekanan,
      ),
    cabutLayanan: (partnerId, jenisId, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/partners/{partner_id}/services/{service_type_id}/remove", {
          ...jalur(partnerId, jenisId),
          body: { delete_reason: alasan.trim() },
        }),
        (d) => d as { removed: boolean },
      ),
    unggahGambar: async (id, berkas) => {
      const gagalGambar = (h: Gagal): Gagal =>
        h.kode === KODE_CSRF_DITOLAK ? h : { ...h, pesan: PESAN_GAMBAR[h.status] ?? h.pesan };
      const slot = await kerjakan(
        c.POST("/backoffice/v1/service-types/{service_type_id}/image-upload-slots", {
          params: { path: { service_type_id: id } },
          body: { content_type: berkas.type, size_bytes: berkas.size },
        }),
        (d) => d as S["PartnerUploadSlotDto"],
      );
      if (!slot.ok) return gagalGambar(slot);
      try {
        // URL bertanda tangan ke object storage (ADR-018): tanpa cookie dan tanpa CSRF. Isi diperiksa backend saat dipasang.
        const s = slot.data;
        let res: Response;
        if (s.method === "post") {
          const f = new FormData();
          for (const p of s.fields) f.append(p.name, p.value);
          f.append("file", berkas);
          res = await fetchUnggah(s.url, { method: "POST", body: f, credentials: "omit", referrerPolicy: "no-referrer" });
        } else {
          const h = new Headers();
          for (const p of s.headers) h.set(p.name, p.value);
          res = await fetchUnggah(s.url, { method: "PUT", body: berkas, headers: h, credentials: "omit", referrerPolicy: "no-referrer" });
        }
        if (!res.ok) return galatKatalog(503, null);
      } catch {
        return galatKatalog(503, null);
      }
      const h = await kerjakan(
        c.PUT("/backoffice/v1/service-types/{service_type_id}/image", {
          params: { path: { service_type_id: id } },
          body: { upload_slot_id: slot.data.upload_slot_id },
        }),
        (d) => d as JenisLayanan,
      );
      return h.ok ? h : gagalGambar(h);
    },
    lepasGambar: async (id) => {
      const h = await kerjakan(
        c.DELETE("/backoffice/v1/service-types/{service_type_id}/image", { params: { path: { service_type_id: id } } }),
        (d) => d as JenisLayanan,
      );
      if (h.ok || h.kode === KODE_CSRF_DITOLAK) return h;
      return { ...h, pesan: PESAN_GAMBAR[h.status] ?? h.pesan };
    },
    bacaGambar: async (id) => {
      const f = fetchBff ?? fetch;
      let r: Response;
      try {
        r = await f(
          new Request(new URL(`${basis}/backoffice/v1/service-types/${encodeURIComponent(id)}/image`, location.origin), {
            headers: { "x-csrf-token": csrfToken, accept: "image/png, image/jpeg" },
          }),
        );
      } catch {
        return galatKatalog(503, null);
      }
      if (!r.ok) return galatKatalog(r.status, await r.json().catch(() => null));
      const jenis = r.headers.get("content-type") ?? "";
      if (!(JENIS_GAMBAR as readonly string[]).some((j) => jenis.startsWith(j))) return galatKatalog(502, null);
      return { ok: true, data: await r.blob() };
    },
  };
}
