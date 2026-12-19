import { createBackofficeClient, RC, bacaData, bacaItems } from "@rs/api-client";
import { galat, BASIS_BFF, type Gagal, type Hasil, type OpsiKlien } from "../verifikasi/klien.ts";
import type { JenisLayanan, JenisPaket, LayananRekanan, PerlakuanPpn, RekananPilihan } from "./model.ts";

export type { Gagal, Hasil };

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
  401: "Sesi Anda berakhir. Masuk lagi untuk melanjutkan.",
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
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienKatalog(csrfToken: string, opsi: OpsiKlien = {}): KlienKatalog {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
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
  };
}
