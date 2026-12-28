import {
  RC,
  bacaData,
  bacaGalat,
  bacaHalaman,
  createKorporatClient,
  pesanPerIsian,
  type HalamanApi,
  type KorporatComponents,
} from "@rs/api-client";
import { BASIS_BFF, galat, type Gagal, type Hasil, type OpsiKlien } from "../hr/klien.ts";

type S = KorporatComponents["schemas"];

export type RingkasanPesanan = S["CorporateOrderSummaryDto"];
export type DetailPesanan = S["CorporateOrderDetailDto"];
export type StatusPesanan = S["CorporateOrderStatusDto"];
export type LokasiPesanan = S["CorporateOrderLocationDto"];
export type HargaTerkunci = S["CorporateOrderLockedPriceDto"];
export type InvoicePesanan = S["CorporateOrderInvoiceDto"];
export type StatusInvoice = S["CorporateInvoiceStatusDto"];
export type RingkasanHarga = S["CorporateOrderQuoteDto"];
export type IsianPesanan = S["CorporateOrderQuoteRequest"];
export type IsianPratinjau = S["CorporateOrderParticipantPreviewRequest"];
export type PratinjauPeserta = S["CorporateOrderParticipantPreviewDto"];
export type PesertaPratinjau = S["CorporateOrderPreviewParticipantDto"];
export type StatusJumlah = S["CorporateOrderCountStatusDto"];
export type PesertaPesanan = S["CorporateOrderParticipantDto"];
export type PilihanPesertaPesanan = S["CorporateOrderParticipantSelectionDto"];
export type UndanganPeserta = S["CorporateInvitationDto"];
export type StatusUndangan = S["CorporateInvitationStatusDto"];
/** Jumlah peserta seluruh pesanan per status undangan (TD-1360), tidak dipengaruhi saringan dan halaman. */
export type RingkasanUndangan = S["CorporateInvitationCountsDto"];
/** Saringan daftar peserta pesanan: satu status undangan, atau `needs_action` = Perlu tindakan (TD-1360). */
export type SaringanUndangan = StatusUndangan | "needs_action";

/**
 * Satu halaman peserta pesanan. `ringkasan` = jumlah per status undangan seluruh pesanan dari server; hanya ada di
 * halaman pertama (tanpa cursor, TD-2762). Tidak ada di halaman lanjutan (layar mempertahankan ringkasan halaman
 * pertama) atau bila server tidak mengirimnya di halaman pertama (layar tidak menampilkan ringkasan).
 */
export interface HalamanPesertaPesanan extends HalamanApi<PesertaPesanan> {
  readonly ringkasan?: RingkasanUndangan;
}
/** Jumlah pesanan seluruh perusahaan per status (TD-854), tidak dipengaruhi saringan status, pencarian, dan halaman. */
export type JumlahStatusPesanan = S["CorporateOrderStatusCountsDto"];

/**
 * Satu halaman daftar pesanan. `jumlah` = jumlah per status seluruh pesanan perusahaan dari server; tidak ada bila server
 * tidak mengirimnya atau isinya tidak sah, sehingga layar tidak menampilkan tab status.
 */
export interface HalamanPesanan extends HalamanApi<RingkasanPesanan> {
  readonly jumlah?: JumlahStatusPesanan;
}
export type RekapKehadiran = S["CorporateAttendanceRecapDto"];
export type PesertaKehadiran = S["CorporateAttendanceItemDto"];
export type StatusKehadiran = S["CorporateAttendanceStatusDto"];
type IsiEksporKehadiran = S["CorporateAttendanceExportDto"];
export type DaftarRingkasanHasil = S["CorporateResultSummaryListDto"];
export type PesertaRingkasanHasil = S["CorporateResultSummaryItemDto"];
export type DetailRingkasanHasil = S["CorporateResultSummaryDetailDto"];
export type KesimpulanHasil = S["CorporateResultConclusionDto"];
type IsiEksporRingkasanHasil = S["CorporateResultSummaryExportDto"];

/** Berkas CSV (rekap kehadiran, ringkasan hasil): isi dan nama berkas dari server. */
export interface BerkasKehadiran {
  readonly isi: Blob;
  readonly namaBerkas: string;
}

/** Galat ringkasan/konfirmasi: galat umum ditambah pesan per isian dari server (`errors[]`, ADR-034). */
export interface GagalPesanan extends Gagal {
  readonly isian: Readonly<Record<string, string>>;
}
export type HasilPesanan<T> = { readonly ok: true; readonly data: T } | GagalPesanan;

/** Hasil konfirmasi: `baru` = pesanan dibuat (201); `false` = kiriman ulang yang mengembalikan pesanan yang sama (200, KU-05). */
export interface HasilKonfirmasi {
  readonly pesanan: DetailPesanan;
  readonly baru: boolean;
}

/** Kode 409 ringkasan/konfirmasi pesanan (docs/05-response-codes.md). */
export const KODE_MELEBIHI_MAKSIMAL = RC.pesananMelebihiMaksimal;
export const KODE_TARIF_PAJAK_BELUM_DIATUR = RC.pesananTarifPajakBelumDiatur;
export const KODE_RINGKASAN_BERUBAH = RC.pesananRingkasanBerubah;
export const KODE_RINGKASAN_SUDAH_DIPAKAI = RC.kunciIdempotensiDipakai;
/** Daftar peserta berubah sejak pratinjau (US-1906 AC4, CR-051 P4): pratinjau terbaru dimuat ulang. */
export const KODE_PESERTA_BERUBAH = RC.pesananPesertaBerubah;

/** Teks per kode, dipilih dari kode (bukan isi respons mentah). */
const PESAN_KODE_PESANAN: Record<string, string> = {
  [KODE_MELEBIHI_MAKSIMAL]:
    "Jumlah peserta melebihi maksimal layanan. Hubungi kami untuk pesanan dengan peserta lebih banyak.",
  [KODE_TARIF_PAJAK_BELUM_DIATUR]: "Pesanan belum dapat dibuat karena pengaturan pajak belum lengkap. Hubungi kami.",
  [KODE_RINGKASAN_BERUBAH]: "Harga atau ketersediaan layanan berubah. Tinjau ringkasan terbaru lalu konfirmasi ulang.",
  [KODE_RINGKASAN_SUDAH_DIPAKAI]: "Ringkasan ini sudah dipakai untuk pesanan lain. Lihat ringkasan baru lalu konfirmasi.",
  [KODE_PESERTA_BERUBAH]: "Daftar peserta berubah sejak Anda melihatnya. Tinjau daftar peserta terbaru lalu lanjutkan.",
  [RC.konflikStatus]: "Pesanan sedang diproses. Coba lagi sebentar lagi.",
};

/** Pesanan sudah menerima pembayaran (US-1920 AC4): tidak dapat dibatalkan di web, arahkan ke Layanan Pelanggan. */
export const KODE_SUDAH_DIBAYAR = RC.pesananSudahDibayar;

/**
 * Teks galat pembatalan pesanan (US-1920 AC3, AC4, AC6), dipilih dari kode. `3005` = pesanan tidak lagi Menunggu
 * pembayaran atau invoicenya baru saja diubah; keduanya diarahkan ke Layanan Pelanggan karena pembatalan setelah
 * pembayaran dan refund tidak ada di rilis ini (PT-63).
 */
const PESAN_KODE_BATAL: Record<string, string> = {
  [RC.konflikStatus]:
    "Pesanan ini tidak lagi menunggu pembayaran atau invoicenya baru saja diubah, sehingga tidak dapat dibatalkan di sini. Hubungi Layanan Pelanggan.",
  [KODE_SUDAH_DIBAYAR]:
    "Pesanan ini sudah menerima pembayaran sehingga tidak dapat dibatalkan di sini. Hubungi Layanan Pelanggan.",
};

/**
 * Teks galat kirim ulang undangan (US-1908 AC1b), dipilih dari kode. `503` = pengaturan undangan belum lengkap atau
 * layanan sedang tidak tersedia.
 */
const PESAN_KODE_UNDANGAN: Record<string, string> = {
  [RC.batasKirimUlangUndangan]: "Batas kirim ulang undangan hari ini sudah tercapai. Coba lagi besok.",
  [RC.undanganTidakDapatDikirimUlang]:
    "Undangan peserta ini tidak dapat dikirim ulang saat ini. Muat ulang halaman untuk melihat status terbaru.",
};
const PESAN_STATUS_UNDANGAN: Record<number, string> = {
  404: "Peserta ini tidak ada di daftar pesanan.",
  503: "Kirim ulang undangan belum tersedia. Coba lagi nanti atau hubungi Layanan Pelanggan.",
};

/** Rekap kehadiran (US-1912): pesanan belum Terjadwal atau Selesai dijawab `409` `3290`. */
export const KODE_KEHADIRAN_BELUM_TERSEDIA = RC.kehadiranBelumTersedia;
/** Ringkasan hasil (US-1914): pesanan belum Terjadwal atau Selesai dijawab `409` `3292`. */
export const KODE_RINGKASAN_HASIL_BELUM_TERSEDIA = RC.ringkasanHasilBelumTersedia;

const PESAN_STATUS_PESANAN: Record<number, string> = {
  404: "Layanan atau grup peserta ini tidak tersedia lagi. Pilih ulang layanan atau grup.",
  422: "Periksa isian yang ditandai lalu coba lagi.",
};

function galatPesanan(status: number, badan: unknown): GagalPesanan {
  const umum = galat(status, badan);
  const kode = umum.kode;
  const pesan =
    (kode === null ? undefined : PESAN_KODE_PESANAN[kode]) ?? PESAN_STATUS_PESANAN[status] ?? umum.pesan;
  return { ...umum, pesan, isian: status === 422 ? pesanPerIsian(bacaGalat(badan)) : {} };
}

export type { Gagal, Hasil, HalamanApi };

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Jumlah pesanan per halaman daftar (server: bawaan 20, maksimum 100). */
export const UKURAN_HALAMAN = 20;
/** Peserta per halaman pratinjau dan daftar peserta pesanan (server: bawaan 20, maksimum 100). */
export const UKURAN_HALAMAN_PESERTA = 50;

export interface KlienPesanan {
  /**
   * Pesanan perusahaan sesi, terbaru dulu; `cursor` = `nextCursor` halaman sebelumnya dengan saringan yang sama; `q` =
   * nomor pesanan penuh atau sebagian (TD-910); `status` = hanya pesanan berstatus itu (tab status, TD-854). Membawa
   * jumlah per status seluruh pesanan perusahaan bila server mengirimnya.
   */
  daftar(cursor?: string, q?: string, status?: StatusPesanan): Promise<Hasil<HalamanPesanan>>;
  /** Detail satu pesanan. Pesanan perusahaan lain dijawab server sama dengan yang tidak ada (404, US-1904 AC3). */
  detail(id: string): Promise<Hasil<DetailPesanan>>;
  /** Ringkasan harga dari server (US-1906 AC1); tidak menyimpan apa pun. */
  ringkas(isian: IsianPesanan): Promise<HasilPesanan<RingkasanHarga>>;
  /** Konfirmasi ringkasan yang disetujui (US-1906 AC2-AC4): server menghitung ulang dan mengunci harga. */
  konfirmasi(ringkasan: RingkasanHarga, isian: IsianPesanan): Promise<HasilPesanan<HasilKonfirmasi>>;
  /**
   * Pratinjau peserta pilihan grup atau semua peserta (US-1906 AC1b-AC1e, CR-051 P4): jumlah orang unik, penanda
   * minimal/maksimal paket, sidik himpunan, satu halaman peserta dengan kontak tersamar. Tidak menyimpan apa pun.
   */
  pratinjau(isian: IsianPratinjau): Promise<HasilPesanan<PratinjauPeserta>>;
  /**
   * Peserta beku satu pesanan (snapshot saat konfirmasi), urut nama; `cursor` = `nextCursor` halaman sebelumnya dengan
   * `saringan` yang sama; `saringan` = hanya peserta berstatus undangan itu (TD-1360). Halaman pertama (tanpa `cursor`)
   * membawa ringkasan jumlah per status undangan seluruh pesanan; halaman lanjutan tidak (TD-2762).
   */
  peserta(id: string, cursor?: string, saringan?: SaringanUndangan): Promise<Hasil<HalamanPesertaPesanan>>;
  /**
   * Batalkan pesanan yang masih Menunggu pembayaran beserta invoicenya (US-1920 AC1). Kiriman ulang atas pesanan yang
   * sudah dibatalkan dijawab pesanan yang sama (KU-05). Mengembalikan detail pesanan terbaru.
   */
  batalkan(id: string): Promise<Hasil<DetailPesanan>>;
  /**
   * Kirim ulang undangan satu peserta pesanan (US-1908 AC1b): undangan terbuka dibatalkan dan undangan baru dikirim ke
   * email peserta di daftar pesanan. Mengembalikan status undangan terbaru.
   */
  kirimUlangUndangan(id: string, pesertaId: string): Promise<Hasil<UndanganPeserta>>;
  /**
   * Rekap kehadiran satu pesanan (US-1912 AC1, AC2): jumlah seluruh pesanan dan satu halaman peserta urut nama. Server
   * mencatat pembukaan (E-05). `409` `3290` = pesanan belum Terjadwal atau Selesai.
   */
  kehadiran(id: string, cursor?: string): Promise<Hasil<RekapKehadiran>>;
  /** CSV rekap kehadiran seluruh peserta (US-1912 AC3); server mencatat unduhan (E-12) sebelum isi dikirim. */
  unduhKehadiran(id: string): Promise<Hasil<BerkasKehadiran>>;
  /**
   * Ringkasan hasil peserta satu pesanan (US-1914 AC1, AC2): satu halaman peserta urut nama. Kesimpulan hanya untuk
   * peserta yang persetujuannya aktif saat ini; selain itu `conclusion` kosong (teks seragam). Tanpa jumlah atau agregat
   * (AC7). Server mencatat pembukaan (E-05). `409` `3292` = pesanan belum Terjadwal atau Selesai.
   */
  ringkasanHasil(id: string, cursor?: string): Promise<Hasil<DaftarRingkasanHasil>>;
  /**
   * Ringkasan satu peserta (US-1914 AC2). Jawaban seragam bila tanpa persetujuan aktif atau ringkasan belum ada
   * (`conclusion` kosong); peserta di luar pesanan perusahaan ini `404`.
   */
  ringkasanHasilPeserta(id: string, pesertaId: string): Promise<Hasil<DetailRingkasanHasil>>;
  /** CSV ringkasan hasil seluruh peserta (US-1914 AC5); server mencatat unduhan (E-12) sebelum isi dikirim. */
  unduhRingkasanHasil(id: string): Promise<Hasil<BerkasKehadiran>>;
}

const KUNCI_RINGKASAN_UNDANGAN = [
  "total",
  "needs_action",
  "not_sent",
  "no_email",
  "queued",
  "sent",
  "expired",
  "send_failed",
  "accepted",
  "declined",
  "cancelled",
] as const satisfies readonly (keyof RingkasanUndangan)[];

/** `data.invitation_counts` bila lengkap dan setiap nilainya bilangan bulat ≥ 0; selain itu `null` (ringkasan disembunyikan). */
export function bacaRingkasanUndangan(badan: unknown): RingkasanUndangan | null {
  const data = bacaData(badan);
  if (typeof data !== "object" || data === null) return null;
  const mentah: unknown = (data as Record<string, unknown>)["invitation_counts"];
  if (typeof mentah !== "object" || mentah === null) return null;
  const isi = mentah as Record<string, unknown>;
  const hasil: Partial<Record<(typeof KUNCI_RINGKASAN_UNDANGAN)[number], number>> = {};
  for (const k of KUNCI_RINGKASAN_UNDANGAN) {
    const v = isi[k];
    if (typeof v !== "number" || !Number.isSafeInteger(v) || v < 0) return null;
    hasil[k] = v;
  }
  return hasil as RingkasanUndangan;
}

const KUNCI_JUMLAH_STATUS = [
  "total",
  "awaiting_payment",
  "paid_awaiting_schedule",
  "scheduled",
  "completed",
  "cancelled",
  "closed_manually",
] as const satisfies readonly (keyof JumlahStatusPesanan)[];

/** `data.status_counts` bila lengkap dan setiap nilainya bilangan bulat ≥ 0; selain itu `null` (tab status disembunyikan). */
export function bacaJumlahStatus(badan: unknown): JumlahStatusPesanan | null {
  const data = bacaData(badan);
  if (typeof data !== "object" || data === null) return null;
  const mentah: unknown = (data as Record<string, unknown>)["status_counts"];
  if (typeof mentah !== "object" || mentah === null) return null;
  const isi = mentah as Record<string, unknown>;
  const hasil: Partial<Record<(typeof KUNCI_JUMLAH_STATUS)[number], number>> = {};
  for (const k of KUNCI_JUMLAH_STATUS) {
    const v = isi[k];
    if (typeof v !== "number" || !Number.isSafeInteger(v) || v < 0) return null;
    hasil[k] = v;
  }
  return hasil as JumlahStatusPesanan;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienPesanan(csrfToken: string, opsi: OpsiKlien = {}): KlienPesanan {
  const fetchBff = opsi.fetch;
  const c = createKorporatClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(p: Promise<Respons>, ambil: (r: Respons) => T): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galat(503, null);
    }
    if (!r.response.ok) return galat(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  const kirim = async <T>(p: Promise<Respons>, ambil: (r: Respons) => T): Promise<HasilPesanan<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return { ...galat(503, null), isian: {} };
    }
    if (!r.response.ok) return galatPesanan(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  const batal = async (p: Promise<Respons>): Promise<Hasil<DetailPesanan>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galat(503, null);
    }
    if (!r.response.ok) {
      const umum = galat(r.response.status, r.error);
      const pesan = umum.kode === null ? undefined : PESAN_KODE_BATAL[umum.kode];
      return pesan === undefined ? umum : { ...umum, pesan };
    }
    return { ok: true, data: bacaData(r.data) as DetailPesanan };
  };
  const undang = async (p: Promise<Respons>): Promise<Hasil<UndanganPeserta>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galat(503, null);
    }
    if (!r.response.ok) {
      const umum = galat(r.response.status, r.error);
      const pesan =
        (umum.kode === null ? undefined : PESAN_KODE_UNDANGAN[umum.kode]) ?? PESAN_STATUS_UNDANGAN[umum.status];
      return pesan === undefined ? umum : { ...umum, pesan };
    }
    return { ok: true, data: bacaData(r.data) as UndanganPeserta };
  };
  return {
    kehadiran: (id, cursor) =>
      kerjakan(
        c.GET("/v1/corporate/orders/{corporate_order_id}/attendance", {
          params: {
            path: { corporate_order_id: id },
            query: { limit: UKURAN_HALAMAN_PESERTA, ...(cursor === undefined ? {} : { cursor }) },
          },
        }),
        (r) => bacaData(r.data) as RekapKehadiran,
      ),
    unduhKehadiran: async (id) => {
      const h = await kerjakan(
        c.GET("/v1/corporate/orders/{corporate_order_id}/attendance-export", { params: { path: { corporate_order_id: id } } }),
        (r) => bacaData(r.data) as IsiEksporKehadiran,
      );
      if (!h.ok) return h;
      // Isi CSV dikirim di amplop JSON (ADR-034); hanya jenis CSV dan nama berkas aman yang diterima.
      if (!h.data.content_type.startsWith("text/csv")) return galat(502, null);
      const nama = /^[A-Za-z0-9._-]{1,100}$/.test(h.data.file_name) ? h.data.file_name : "kehadiran.csv";
      return { ok: true, data: { isi: new Blob([h.data.content], { type: "text/csv;charset=utf-8" }), namaBerkas: nama } };
    },
    ringkasanHasil: (id, cursor) =>
      kerjakan(
        c.GET("/v1/corporate/orders/{corporate_order_id}/result-summaries", {
          params: {
            path: { corporate_order_id: id },
            query: { limit: UKURAN_HALAMAN_PESERTA, ...(cursor === undefined ? {} : { cursor }) },
          },
        }),
        (r) => bacaData(r.data) as DaftarRingkasanHasil,
      ),
    ringkasanHasilPeserta: (id, pesertaId) =>
      kerjakan(
        c.GET("/v1/corporate/orders/{corporate_order_id}/result-summaries/{corporate_participant_id}", {
          params: { path: { corporate_order_id: id, corporate_participant_id: pesertaId } },
        }),
        (r) => bacaData(r.data) as DetailRingkasanHasil,
      ),
    unduhRingkasanHasil: async (id) => {
      const h = await kerjakan(
        c.GET("/v1/corporate/orders/{corporate_order_id}/result-summary-export", { params: { path: { corporate_order_id: id } } }),
        (r) => bacaData(r.data) as IsiEksporRingkasanHasil,
      );
      if (!h.ok) return h;
      if (!h.data.content_type.startsWith("text/csv")) return galat(502, null);
      const nama = /^[A-Za-z0-9._-]{1,100}$/.test(h.data.file_name) ? h.data.file_name : "ringkasan-hasil.csv";
      return { ok: true, data: { isi: new Blob([h.data.content], { type: "text/csv;charset=utf-8" }), namaBerkas: nama } };
    },
    kirimUlangUndangan: (id, pesertaId) =>
      undang(
        c.POST("/v1/corporate/orders/{corporate_order_id}/participants/{corporate_participant_id}/invitation-resends", {
          params: { path: { corporate_order_id: id, corporate_participant_id: pesertaId } },
        }),
      ),
    batalkan: (id) =>
      batal(c.POST("/v1/corporate/orders/{corporate_order_id}/cancel", { params: { path: { corporate_order_id: id } } })),
    ringkas: (isian) =>
      kirim(c.POST("/v1/corporate/order-quotes", { body: isian }), (r) => bacaData(r.data) as RingkasanHarga),
    konfirmasi: (ringkasan, isian) =>
      kirim(
        c.POST("/v1/corporate/orders", {
          body: { ...isian, quote_id: ringkasan.quote_id, quote_version: ringkasan.quote_version },
        }),
        (r) => ({ pesanan: bacaData(r.data) as DetailPesanan, baru: r.response.status === 201 }),
      ),
    pratinjau: (isian) =>
      kirim(
        c.POST("/v1/corporate/order-participant-previews", { body: isian }),
        (r) => bacaData(r.data) as PratinjauPeserta,
      ),
    peserta: (id, cursor, saringan) =>
      kerjakan(
        c.GET("/v1/corporate/orders/{corporate_order_id}/participants", {
          params: {
            path: { corporate_order_id: id },
            query: {
              limit: UKURAN_HALAMAN_PESERTA,
              ...(cursor === undefined ? {} : { cursor }),
              ...(saringan === undefined ? {} : { invitation_status: saringan }),
            },
          },
        }),
        (r): HalamanPesertaPesanan => {
          const halaman = bacaHalaman<PesertaPesanan>(r.data);
          const ringkasan = bacaRingkasanUndangan(r.data);
          return ringkasan === null ? halaman : { ...halaman, ringkasan };
        },
      ),
    daftar: (cursor, q, status) =>
      kerjakan(
        c.GET("/v1/corporate/orders", {
          params: {
            query: {
              limit: UKURAN_HALAMAN,
              ...(cursor === undefined ? {} : { cursor }),
              ...(q === undefined ? {} : { q }),
              ...(status === undefined ? {} : { status }),
            },
          },
        }),
        (r): HalamanPesanan => {
          const halaman = bacaHalaman<RingkasanPesanan>(r.data);
          const jumlah = bacaJumlahStatus(r.data);
          return jumlah === null ? halaman : { ...halaman, jumlah };
        },
      ),
    detail: (id) =>
      kerjakan(
        c.GET("/v1/corporate/orders/{corporate_order_id}", { params: { path: { corporate_order_id: id } } }),
        (r) => bacaData(r.data) as DetailPesanan,
      ),
  };
}
