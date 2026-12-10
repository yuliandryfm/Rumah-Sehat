// Fixture katalog dan tarif pajak untuk E2E pesanan korporat (KHUSUS E2E, CR-047). Data master rekanan, jenis
// layanan, harga rekanan, aturan margin, dan tarif PPN dibuat langsung lewat superuser database uji (pola
// lib/fixture.ts, KEPUTUSAN-970/974/976): pembuatan master lewat Backoffice bukan cakupan uji ini. Semua nilai sintetis.

import { randomBytes } from "node:crypto";
import { E2E } from "./lingkungan.ts";
import { sql, uuidv7 } from "./fixture.ts";

export interface PaketUji {
  /** `catalog_item_id` (pilihan layanan rekanan). */
  readonly idPaket: string;
  readonly namaLayanan: string;
  readonly namaRekanan: string;
  /** Harga rekanan per peserta (tidak pernah tampil di web korporat). */
  readonly hargaRekanan: number;
  readonly min: number;
  readonly maks: number;
  readonly onsite: boolean;
}

export interface OpsiPaket {
  readonly awalan: string;
  readonly hargaRekanan: number;
  /** Margin persen (basis poin) untuk rekanan; `null` = tanpa `margin_rule` (margin default berlaku, KEPUTUSAN-1310). */
  readonly marginBp: number | null;
  readonly min: number;
  readonly maks: number;
  readonly onsite: boolean;
}

/**
 * Rekanan Aktif + profil pajak PKP sintetis (NPWP dummy nol, CR-057 Paket 1B) + jenis layanan kena PPN + pilihan layanan +
 * harga rekanan berlaku sekarang (satu paket katalog).
 */
export function buatPaket(o: OpsiPaket): PaketUji {
  const hex = randomBytes(3).toString("hex");
  const namaRekanan = `Klinik ${o.awalan} ${hex}`;
  const namaLayanan = `Paket MCU ${o.awalan} ${hex}`;
  const rekanan = uuidv7();
  const jenis = uuidv7();
  const penawaran = uuidv7();
  const aturanMargin =
    o.marginBp === null
      ? ""
      : `INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from)
           VALUES ('${uuidv7()}', :'rekanan', 'percent', ${String(Math.trunc(o.marginBp))}, now());`;
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name,
                              time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at)
       VALUES (:'rekanan', :'nama_rekanan', :'nama_rekanan', 'clinic', 'Jl. Uji Sintetis No. 2', 'DKI Jakarta',
               'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
     ${aturanMargin}
     INSERT INTO app.partner_tax_profile (id, partner_id, is_pkp, npwp, effective_from)
       VALUES ('${uuidv7()}', :'rekanan', true, '0000000000000000', now());
     INSERT INTO app.service_type (id, code, name, description, package_kind, tax_treatment)
       VALUES (:'jenis', :'kode', :'nama_layanan', 'Isi paket sintetis E2E', 'mass_mcu', 'taxable');
     INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available)
       VALUES (:'penawaran', :'rekanan', :'jenis', ${o.onsite ? "true" : "false"});
     INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants,
                                            effective_from)
       VALUES ('${uuidv7()}', :'penawaran', ${String(Math.trunc(o.hargaRekanan))}, ${String(Math.trunc(o.min))},
               ${String(Math.trunc(o.maks))}, now());`,
    { rekanan, jenis, penawaran, nama_rekanan: namaRekanan, nama_layanan: namaLayanan, kode: `mcu_${hex}` },
  );
  return { idPaket: penawaran, namaLayanan, namaRekanan, hargaRekanan: o.hargaRekanan, min: o.min, maks: o.maks, onsite: o.onsite };
}

/**
 * Tarif PPN yang berlaku sekarang (basis poin; 1000 = 10%), ditambah profil pajak Ruang Sehat (PKP, NPWP dummy nol) dan
 * biaya platform kena PPN bila belum ada yang berlaku (CR-057 Paket 1B). Nilai sintetis E2E, bukan data pajak sungguhan.
 * Tanpa salah satunya, ringkasan ditolak `3122`.
 */
export function pasangTarifPpn(tarifBp: number): void {
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from)
       VALUES ('${uuidv7()}', 'ppn', ${String(Math.trunc(tarifBp))}, now());
     INSERT INTO app.platform_tax_profile (id, is_pkp, npwp, effective_from)
       SELECT '${uuidv7()}', true, '0000000000000000', now()
        WHERE NOT EXISTS (SELECT 1 FROM app.platform_tax_profile WHERE deleted_at IS NULL AND effective_from <= now());
     INSERT INTO app.corporate_fee_tax_treatment (id, fee_kind, tax_treatment, effective_from)
       SELECT '${uuidv7()}', 'platform_fee', 'taxable', now()
        WHERE NOT EXISTS (SELECT 1 FROM app.corporate_fee_tax_treatment
                           WHERE fee_kind = 'platform_fee' AND deleted_at IS NULL AND effective_from <= now());`,
  );
}

/** Pembagian bilangan bulat non-negatif dibulatkan setengah ke atas (AB-11a). */
export function bulatSetengahKeAtas(pembilang: number, penyebut: number): number {
  return Math.floor((2 * pembilang + penyebut) / (2 * penyebut));
}

/** Rupiah seperti tampilan web korporat (`Rp10.511`). */
export function rupiah(n: number): string {
  return `Rp${String(n).replace(/\B(?=(\d{3})+(?!\d))/g, ".")}`;
}
