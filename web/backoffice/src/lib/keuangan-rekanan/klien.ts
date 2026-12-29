import { RC, bacaDaftar, bacaData, bacaGalat, bacaHalaman, createBackofficeClient, type BackofficeComponents, type HalamanApi } from "@rs/api-client";
import { BASIS_BFF } from "../verifikasi/klien.ts";
import type { AlasanTolakRekening, JenisBiaya, JenisBiayaRekanan, PerlakuanPajak } from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

type S = BackofficeComponents["schemas"];

export type RingkasanRekanan = S["PartnerFinanceSummaryDto"];
export type KeuanganRekanan = S["PartnerFinanceDetailDto"];
export type Rekening = S["SettlementAccountDto"];
export type ProfilPajak = S["TaxProfileDto"];
export type Perjanjian = S["CorporateAgreementDto"];
export type PengaturanPajak = S["TaxSettingsDto"];
export type PerlakuanBiaya = S["FeeTreatmentDto"];
export type TarifPembayaran = S["PaymentMethodFeeDto"];
/** Isian tarif biaya layanan pembayaran korporat (US-1927); waktu berlaku terpisah. */
export type IsianTarif = Omit<S["CorporatePaymentMethodFeeRequest"], "effective_from">;
/** Tarif biaya layanan pembayaran segmen pasien (TD-749(g), AB-12). */
export type TarifPembayaranPasien = S["PatientPaymentMethodFeeDto"];
/** Isian tarif segmen pasien; waktu berlaku terpisah. */
export type IsianTarifPasien = Omit<S["PatientPaymentMethodFeeRequest"], "effective_from">;
export type BarisMargin = S["MarginRuleDto"];
export type JenisMargin = S["MarginTypeDto"];
export type BarisBiayaRekanan = S["PartnerFeeRuleDto"];
/** Satu baris riwayat tarif PPN PB-21 (US-812 AC4). */
export type BarisTarifPpn = S["TaxRateDto"];
/** Satu halaman riwayat berlaku-mulai (TD-655): terbaru dulu, `nextCursor` untuk halaman berikutnya. */
export type HalamanRiwayat<T> = HalamanApi<T>;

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
  [RC.konflikStatus]:
    "Data sudah berubah: rekening sudah diputuskan, masih ada rekening lain yang menunggu persetujuan, atau waktu berlaku bentrok dengan isian lain. Muat ulang halaman.",
  [RC.rekeningSettlementPemasukMemutuskan]: "Anda yang memasukkan rekening ini, jadi tidak dapat memutuskannya. Minta Verifikator lain.",
  [RC.idSettlementDipakai]: "ID settlement ini sudah dipakai rekening Aktif klinik lain. Periksa kembali ID di DOKU.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Menu ini hanya untuk sub-peran Keuangan atau Verifikator sesuai tugasnya.",
  404: "Data tidak ditemukan.",
  413: "Ukuran berkas melebihi batas.",
  415: "Hanya berkas PDF, JPG, atau PNG yang diizinkan.",
  422: "Isian tidak valid. Periksa isian yang ditandai.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Galat dari respons API (ADR-034). Isi galat mentah tidak pernah ditampilkan atau dicatat; pesan isian dari server. */
export function galatKeuangan(status: number, badan: unknown): Gagal {
  const g = bacaGalat(badan);
  const pesan = (g.kode === null ? undefined : PESAN_KODE[g.kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode: g.kode, pesan, isian: g.errors };
}

export interface IsianRekening {
  readonly bank_name: string;
  readonly account_holder_name: string;
  readonly account_number: string;
  readonly settlement_id: string;
}

export type KeputusanRekening =
  | { readonly setuju: true; readonly diverifikasiDoku: boolean; readonly alasanNamaBerbeda: string | null }
  | { readonly setuju: false; readonly alasan: AlasanTolakRekening | null };

export interface KlienKeuanganRekanan {
  daftar(): Promise<Hasil<readonly RingkasanRekanan[]>>;
  detail(partnerId: string): Promise<Hasil<KeuanganRekanan>>;
  /** Slot unggah, unggah dokumen ke object storage, lalu simpan rekening (US-1923 AC1). */
  masukkanRekening(partnerId: string, isi: IsianRekening, dokumen: File): Promise<Hasil<{ readonly settlement_account_id: string }>>;
  bukaDokumen(accountId: string): Promise<Hasil<{ readonly url: string }>>;
  putuskan(accountId: string, k: KeputusanRekening): Promise<Hasil<{ readonly status: string }>>;
  tandaiPerjanjian(partnerId: string, berlaku: boolean, berlakuMulai: string | null): Promise<Hasil<unknown>>;
  /** Margin rekanan (US-809 AC1): `nilai` basis poin untuk persen, Rupiah untuk nominal. */
  aturMargin(partnerId: string, jenis: JenisMargin, nilai: number, berlakuMulai: string | null): Promise<Hasil<unknown>>;
  /** Biaya rekanan klinik atau lab (US-810 AC1): `nominal` Rupiah untuk jenis berbayar, `null` untuk `none`. */
  aturBiayaRekanan(partnerId: string, jenis: JenisBiayaRekanan, nominal: number | null, berlakuMulai: string | null): Promise<Hasil<unknown>>;
  /** Riwayat margin berpaginasi cursor, terbaru dulu (TD-655). `cursor` `null` = halaman pertama. */
  riwayatMargin(partnerId: string, cursor: string | null): Promise<Hasil<HalamanRiwayat<BarisMargin>>>;
  /** Riwayat biaya rekanan berpaginasi cursor, terbaru dulu (TD-655). */
  riwayatBiayaRekanan(partnerId: string, cursor: string | null): Promise<Hasil<HalamanRiwayat<BarisBiayaRekanan>>>;
  /** Membatalkan margin mendatang yang belum berlaku, alasan wajib (TD-674). */
  batalkanMargin(partnerId: string, marginRuleId: string, alasan: string): Promise<Hasil<unknown>>;
  /** Membatalkan biaya rekanan mendatang yang belum berlaku, alasan wajib (TD-674). */
  batalkanBiayaRekanan(partnerId: string, partnerFeeRuleId: string, alasan: string): Promise<Hasil<unknown>>;
  /** Tarif PPN PB-21 (US-812 AC4) dalam basis poin; tarif 0 wajib `konfirmasiNol`. `berlakuMulai` `null` = segera. */
  aturTarifPpn(rateBp: number, konfirmasiNol: boolean, berlakuMulai: string | null): Promise<Hasil<unknown>>;
  /** Riwayat tarif PPN berpaginasi cursor, terbaru dulu. */
  riwayatTarifPpn(cursor: string | null): Promise<Hasil<HalamanRiwayat<BarisTarifPpn>>>;
  /** Membatalkan tarif PPN mendatang yang belum berlaku, alasan wajib. */
  batalkanTarifPpn(taxRateId: string, alasan: string): Promise<Hasil<unknown>>;
  profilPajakKlinik(partnerId: string, pkp: boolean, npwp: string | null, berlakuMulai: string | null): Promise<Hasil<unknown>>;
  pengaturanPajak(): Promise<Hasil<PengaturanPajak>>;
  profilPajakRuangSehat(pkp: boolean, npwp: string | null, berlakuMulai: string | null): Promise<Hasil<unknown>>;
  perlakuanBiaya(jenis: JenisBiaya, perlakuan: PerlakuanPajak, berlakuMulai: string | null): Promise<Hasil<unknown>>;
  /** Tarif biaya layanan pembayaran korporat berlaku dan mendatang (CR-057 Paket 1C, US-1927). */
  tarifPembayaran(): Promise<Hasil<readonly TarifPembayaran[]>>;
  simpanTarifPembayaran(isi: IsianTarif, berlakuMulai: string | null): Promise<Hasil<unknown>>;
  /** Tarif biaya layanan pembayaran segmen pasien berlaku dan mendatang (TD-749(g), AB-12). */
  tarifPembayaranPasien(): Promise<Hasil<readonly TarifPembayaranPasien[]>>;
  simpanTarifPembayaranPasien(isi: IsianTarifPasien, berlakuMulai: string | null): Promise<Hasil<unknown>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

export interface OpsiKlien {
  readonly basis?: string;
  readonly fetch?: typeof fetch;
  readonly fetchUnggah?: typeof fetch;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienKeuanganRekanan(csrfToken: string, opsi: OpsiKlien = {}): KlienKeuanganRekanan {
  const fetchUnggah: typeof fetch = opsi.fetchUnggah ?? ((...a) => fetch(...a));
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
      return galatKeuangan(503, null);
    }
    if (!r.response.ok) return galatKeuangan(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  const rekanan = (id: string) => ({ params: { path: { partner_id: id } } });
  const rekening = (id: string) => ({ params: { path: { settlement_account_id: id } } });
  const mulai = (b: string | null) => (b === null ? {} : { effective_from: b });
  const halaman = (id: string, cursor: string | null) => ({ params: { path: { partner_id: id }, query: cursor === null ? {} : { cursor } } });
  return {
    daftar: () => kerjakan(c.GET("/backoffice/v1/partner-finance"), (r) => (bacaDaftar(r.data) ?? []) as readonly RingkasanRekanan[]),
    detail: (id) => kerjakan(c.GET("/backoffice/v1/partners/{partner_id}/finance", rekanan(id)), (r) => bacaData(r.data) as KeuanganRekanan),
    masukkanRekening: async (id, isi, dokumen) => {
      const slot = await kerjakan(
        c.POST("/backoffice/v1/settlement-account-document-upload-slots", { body: { content_type: dokumen.type, size_bytes: dokumen.size } }),
        (r) => bacaData(r.data) as S["PartnerUploadSlotDto"],
      );
      if (!slot.ok) return slot;
      try {
        // URL bertanda tangan ke object storage (ADR-018): tanpa cookie dan tanpa CSRF. Isi berkas diperiksa backend.
        const s = slot.data;
        let res: Response;
        if (s.method === "post") {
          const f = new FormData();
          for (const p of s.fields) f.append(p.name, p.value);
          f.append("file", dokumen);
          res = await fetchUnggah(s.url, { method: "POST", body: f, credentials: "omit", referrerPolicy: "no-referrer" });
        } else {
          const h = new Headers();
          for (const p of s.headers) h.set(p.name, p.value);
          res = await fetchUnggah(s.url, { method: "PUT", body: dokumen, headers: h, credentials: "omit", referrerPolicy: "no-referrer" });
        }
        if (!res.ok) return galatKeuangan(503, null);
      } catch {
        return galatKeuangan(503, null);
      }
      return kerjakan(
        c.POST("/backoffice/v1/partners/{partner_id}/settlement-accounts", { ...rekanan(id), body: { ...isi, upload_slot_id: slot.data.upload_slot_id } }),
        (r) => ({ settlement_account_id: (bacaData(r.data) as S["SettlementAccountCreatedDto"]).settlement_account_id }),
      );
    },
    bukaDokumen: (id) =>
      kerjakan(c.POST("/backoffice/v1/settlement-accounts/{settlement_account_id}/document-download-url", rekening(id)), (r) => ({
        url: (bacaData(r.data) as S["PartnerDocumentUrlDto"]).url,
      })),
    putuskan: (id, k) =>
      kerjakan(
        c.POST("/backoffice/v1/settlement-accounts/{settlement_account_id}/decision", {
          ...rekening(id),
          body: k.setuju
            ? {
                decision: "approve",
                gateway_verified_checked: k.diverifikasiDoku,
                ...(k.alasanNamaBerbeda === null ? {} : { holder_mismatch_reason: k.alasanNamaBerbeda }),
              }
            : { decision: "reject", ...(k.alasan === null ? {} : { reason_code: k.alasan }) },
        }),
        (r) => ({ status: (bacaData(r.data) as S["SettlementDecisionResultDto"]).status }),
      ),
    tandaiPerjanjian: (id, berlaku, b) =>
      kerjakan(c.POST("/backoffice/v1/partners/{partner_id}/corporate-agreements", { ...rekanan(id), body: { in_effect: berlaku, ...mulai(b) } }), (r) =>
        bacaData(r.data),
      ),
    aturMargin: (id, jenis, nilai, b) =>
      kerjakan(
        c.POST("/backoffice/v1/partners/{partner_id}/margin-rules", {
          ...rekanan(id),
          body: { margin_type: jenis, ...(jenis === "percent" ? { percent_bp: nilai } : { fixed_idr: nilai }), ...mulai(b) },
        }),
        (r) => bacaData(r.data),
      ),
    aturBiayaRekanan: (id, jenis, nominal, b) =>
      kerjakan(
        c.POST("/backoffice/v1/partners/{partner_id}/partner-fee-rules", {
          ...rekanan(id),
          body: { fee_type: jenis, ...(nominal === null ? {} : { amount_idr: nominal }), ...mulai(b) },
        }),
        (r) => bacaData(r.data),
      ),
    riwayatMargin: (id, cursor) =>
      kerjakan(c.GET("/backoffice/v1/partners/{partner_id}/margin-rules", halaman(id, cursor)), (r) => bacaHalaman<BarisMargin>(r.data)),
    riwayatBiayaRekanan: (id, cursor) =>
      kerjakan(c.GET("/backoffice/v1/partners/{partner_id}/partner-fee-rules", halaman(id, cursor)), (r) => bacaHalaman<BarisBiayaRekanan>(r.data)),
    batalkanMargin: (id, barisId, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/partners/{partner_id}/margin-rules/{margin_rule_id}/cancel", {
          params: { path: { partner_id: id, margin_rule_id: barisId } },
          body: { reason: alasan },
        }),
        (r) => bacaData(r.data),
      ),
    batalkanBiayaRekanan: (id, barisId, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/partners/{partner_id}/partner-fee-rules/{partner_fee_rule_id}/cancel", {
          params: { path: { partner_id: id, partner_fee_rule_id: barisId } },
          body: { reason: alasan },
        }),
        (r) => bacaData(r.data),
      ),
    aturTarifPpn: (bp, nol, b) =>
      kerjakan(c.POST("/backoffice/v1/tax-rates", { body: { rate_bp: bp, ...(nol ? { confirm_zero_rate: true } : {}), ...mulai(b) } }), (r) =>
        bacaData(r.data),
      ),
    riwayatTarifPpn: (cursor) =>
      kerjakan(c.GET("/backoffice/v1/tax-rates", { params: { query: cursor === null ? {} : { cursor } } }), (r) => bacaHalaman<BarisTarifPpn>(r.data)),
    batalkanTarifPpn: (id, alasan) =>
      kerjakan(c.POST("/backoffice/v1/tax-rates/{tax_rate_id}/cancel", { params: { path: { tax_rate_id: id } }, body: { reason: alasan } }), (r) =>
        bacaData(r.data),
      ),
    profilPajakKlinik: (id, pkp, npwp, b) =>
      kerjakan(
        c.POST("/backoffice/v1/partners/{partner_id}/tax-profiles", {
          ...rekanan(id),
          body: { is_pkp: pkp, ...(npwp === null ? {} : { npwp }), ...mulai(b) },
        }),
        (r) => bacaData(r.data),
      ),
    pengaturanPajak: () => kerjakan(c.GET("/backoffice/v1/tax-settings"), (r) => bacaData(r.data) as PengaturanPajak),
    profilPajakRuangSehat: (pkp, npwp, b) =>
      kerjakan(c.POST("/backoffice/v1/platform-tax-profiles", { body: { is_pkp: pkp, ...(npwp === null ? {} : { npwp }), ...mulai(b) } }), (r) =>
        bacaData(r.data),
      ),
    perlakuanBiaya: (jenis, perlakuan, b) =>
      kerjakan(c.POST("/backoffice/v1/corporate-fee-tax-treatments", { body: { fee_kind: jenis, tax_treatment: perlakuan, ...mulai(b) } }), (r) =>
        bacaData(r.data),
      ),
    tarifPembayaran: () => kerjakan(c.GET("/backoffice/v1/corporate-payment-method-fees"), (r) => (bacaDaftar(r.data) ?? []) as readonly TarifPembayaran[]),
    simpanTarifPembayaran: (isi, b) =>
      kerjakan(c.POST("/backoffice/v1/corporate-payment-method-fees", { body: { ...isi, ...mulai(b) } }), (r) => bacaData(r.data)),
    tarifPembayaranPasien: () =>
      kerjakan(c.GET("/backoffice/v1/patient-payment-method-fees"), (r) => (bacaDaftar(r.data) ?? []) as readonly TarifPembayaranPasien[]),
    simpanTarifPembayaranPasien: (isi, b) =>
      kerjakan(c.POST("/backoffice/v1/patient-payment-method-fees", { body: { ...isi, ...mulai(b) } }), (r) => bacaData(r.data)),
  };
}
