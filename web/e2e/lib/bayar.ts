// Fixture pembayaran invoice korporat lewat payment gateway (KHUSUS E2E, CR-057 Paket 3, US-1921/US-1922). Prasyarat
// klinik dan tarif dibuat langsung lewat superuser database uji (pola lib/katalog.ts, KEPUTUSAN-970/974/976): layar
// Keuangan untuk tarif (backoffice-biaya-pembayaran.spec.ts) dan rekening settlement (backoffice-keuangan-rekanan
// .spec.ts) sudah diuji di spec masing-masing, bukan cakupan uji ini. Semua nilai sintetis: rekening, ID settlement,
// dokumen kepemilikan, DEK, dan tarif bukan data sungguhan dan tidak pernah dikirim ke penyedia mana pun (stack E2E
// memakai DOKU SIMULASI, KEPUTUSAN-1773).

import { randomBytes } from "node:crypto";
import { E2E } from "./lingkungan.ts";
import { sql, uuidv7 } from "./fixture.ts";

/** Kode metode hanya huruf: kode audit menolak deret angka panjang (pola test Rust `corporate_gateway_payments.rs`). */
function akhiranHuruf(): string {
  return randomBytes(4)
    .toString("hex")
    .toUpperCase()
    .replace(/\d/g, (c) => String.fromCharCode(71 + Number(c)));
}

export interface MetodeUji {
  /** `VIRTUAL_ACCOUNT_BANK_UJI_<HURUF>` (unik per run, supaya tidak bertabrakan dengan spec lain di stack yang sama). */
  readonly kodeVa: string;
  /** Nama bank seperti diturunkan web dari kode (`BANK UJI <HURUF>`). */
  readonly bankVa: string;
  /** Nama tampilan tarif VA (diisi Keuangan di production). */
  readonly namaVa: string;
}

/**
 * Klinik pelaksana penawaran `idPenawaran` siap menerima pembayaran korporat (US-1921 AC8): rekening settlement Aktif
 * (nomor terenkripsi tiruan, 4 digit terakhir 1234, dokumen kepemilikan tiruan), perjanjian korporat berlaku, dan
 * perlakuan PPN biaya layanan pembayaran (ADR-036 butir 4). `dibuatOleh` = akun admin uji (FK `created_by`).
 */
export function klinikSiapBayar(idPenawaran: string, dibuatOleh: string): void {
  const hex = randomBytes(6).toString("hex");
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at)
       VALUES (:'berkas', 'license_document', :'kunci_objek', 'partner_bank_document', 'application/pdf', 10,
               decode(:'sha', 'hex'), now());
     INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref)
       VALUES (:'dek', 'partner_bank_account', :'rekening', '\\x0102', 'openbao-transit:transit:rs-dek-kek:v1');
     INSERT INTO app.partner_bank_account
         (id, created_by, partner_id, bank_code, account_holder_name, account_number_enc, account_number_last4,
          data_key_id, gateway_recipient_ref, ownership_document_file_id, approval_status)
       SELECT :'rekening', :'admin', o.partner_id, 'Bank Sintetis', 'PT Klinik Sintetis',
              decode('01' || repeat('00', 28), 'hex'), right('0001234', 4), :'dek', :'settlement', :'berkas', 'active'
         FROM app.partner_service_offer o WHERE o.id = :'penawaran';
     INSERT INTO app.partner_corporate_agreement (id, partner_id, in_effect, effective_from)
       SELECT :'perjanjian', o.partner_id, true, now() FROM app.partner_service_offer o WHERE o.id = :'penawaran';
     INSERT INTO app.corporate_fee_tax_treatment (id, fee_kind, tax_treatment, effective_from)
       SELECT :'ppn_biaya', 'payment_fee', 'taxable', now()
        WHERE NOT EXISTS (SELECT 1 FROM app.corporate_fee_tax_treatment
                           WHERE fee_kind = 'payment_fee' AND deleted_at IS NULL AND effective_from <= now());`,
    {
      berkas: uuidv7(),
      kunci_objek: `e2e-bayar-${hex}`,
      sha: randomBytes(32).toString("hex"),
      dek: uuidv7(),
      rekening: uuidv7(),
      admin: dibuatOleh,
      settlement: `SBA-UJI-${hex.toUpperCase()}`,
      penawaran: idPenawaran,
      perjanjian: uuidv7(),
      ppn_biaya: uuidv7(),
    },
  );
}

/**
 * Tarif korporat berlaku sekarang: QRIS persen 0,7% dipotong dari bagian klinik (HR tidak dikenai biaya, AB-12 varian
 * korporat) dan satu virtual account bertarif tetap `biayaVa` dibebankan ke pembayar. Angka sintetis E2E, bukan tarif
 * DOKU sungguhan (PT-36).
 */
export function pasangTarifBayar(biayaVa: number): MetodeUji {
  const huruf = akhiranHuruf();
  const kodeVa = `VIRTUAL_ACCOUNT_BANK_UJI_${huruf}`;
  const namaVa = `Virtual Account Bank Uji ${huruf}`;
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, percent_bp, charged_to,
                                         effective_from)
       VALUES (:'qris', 'corporate', 'QRIS', 'QRIS', 'percent', 70, 'partner_share', now());
     INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, fixed_idr, charged_to,
                                         effective_from)
       VALUES (:'va', 'corporate', :'kode', :'nama', 'fixed', ${String(Math.trunc(biayaVa))}, 'payer', now());`,
    { qris: uuidv7(), va: uuidv7(), kode: kodeVa, nama: namaVa },
  );
  return { kodeVa, bankVa: `BANK UJI ${huruf}`, namaVa };
}

/** Tarif VA baru yang berlaku sejak sekarang (Keuangan mengubah tarif setelah HR membuka daftar metode, US-1921 AC9). */
export function ubahTarifVa(m: MetodeUji, biayaVa: number): void {
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, fixed_idr, charged_to,
                                         effective_from)
       VALUES (:'id', 'corporate', :'kode', :'nama', 'fixed', ${String(Math.trunc(biayaVa))}, 'payer', now());`,
    { id: uuidv7(), kode: m.kodeVa, nama: m.namaVa },
  );
}

/** Jumlah percobaan pembayaran per status untuk satu invoice (`status=jumlah` dipisah koma, urut status). */
export function percobaanInvoice(idInvoice: string): string {
  return sql(
    E2E.dbSuperuser(),
    `SELECT coalesce(string_agg(status || '=' || n::text, ',' ORDER BY status), '')
       FROM (SELECT s.status, count(*) AS n
               FROM app.b2b_payment_attempt a
               JOIN app.b2b_payment_attempt_state s ON s.b2b_payment_attempt_id = a.id
              WHERE a.b2b_invoice_id = :'id'
              GROUP BY s.status) x`,
    { id: idInvoice },
  );
}
