// Fixture invoice lewat jatuh tempo untuk E2E tagihan korporat (KHUSUS E2E, CR-047 Paket 5b). Invoice immutable dan
// tanggalnya dari jam aplikasi, jadi invoice yang sudah melewati jatuh tempo tidak dapat dibuat lewat UI tanpa menggeser
// jam proses `api`. Sebagai gantinya satu pesanan + harga terkunci + invoice Terbit bertanggal terbit 30 hari lalu (WIB)
// dibuat lewat superuser database uji (pola lib/katalog.ts, KEPUTUSAN-970/974/976), dengan nominal dihitung di SQL memakai
// ekspresi yang sama dengan CHECK harga terkunci dan trigger nominal invoice; skema menolak baris yang tidak konsisten.
// Status "Lewat jatuh tempo" sendiri tetap diturunkan API saat dibaca (KEPUTUSAN-1371), bukan ditulis fixture.

import { randomBytes } from "node:crypto";
import { E2E } from "./lingkungan.ts";
import { sql, uuidv7 } from "./fixture.ts";

/** Alfabet nomor invoice (KEPUTUSAN-1320: 32 karakter, tanpa I, L, O, U). */
const ALFABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

export interface InvoiceLama {
  readonly id: string;
  readonly nomor: string;
  /** Tanggal terbit dan jatuh tempo (`YYYY-MM-DD`, WIB). */
  readonly terbit: string;
  readonly jatuhTempo: string;
  readonly total: number;
  /** Nomor pesanan `PK-YYMMDD-XXXXXX` (TD-573), bertanggal hari pesanan dibuat (hari ini, WIB). */
  readonly nomorPesanan: string;
}

function akhiranAcak(): string {
  return [...randomBytes(6)].map((b) => ALFABET[b % 32] ?? "0").join("");
}

/**
 * Pesanan perusahaan bernomor NIB `nib` atas paket bernama `namaLayanan` (rekanan WAJIB punya aturan margin persen),
 * `peserta` peserta, dengan invoice Terbit bertanggal terbit `hariLalu` hari lalu (WIB) dan jatuh tempo 14 hari
 * sesudahnya. Bentuk invoice lama sebelum CR-057 Paket 4A: rekening tujuan tersalin (rekening uji proses `api`,
 * `CORPORATE_BILLING_*` di scripts/e2e-korporat.sh) tanpa salinan penerbit; HR tetap tidak pernah melihat rekeningnya.
 */
export function invoiceLewatJatuhTempo(nib: string, emailHr: string, namaLayanan: string, peserta: number, hariLalu: number): InvoiceLama {
  const pesanan = uuidv7();
  const invoice = uuidv7();
  const akhiran = akhiranAcak();
  const akhiranPesanan = akhiranAcak();
  const keluaran = sql(
    E2E.dbSuperuser(),
    `BEGIN;
     CREATE TEMP TABLE f ON COMMIT DROP AS
       SELECT c.id AS klien, c.legal_name, c.npwp, c.office_address, a.id AS hr, o.id AS penawaran, o.partner_id AS rekanan,
              s.name AS layanan, p.display_name AS nama_rekanan, pr.id AS harga_id, pr.price_idr AS harga_rekanan,
              pr.min_participants AS mn, pr.max_participants AS mx, m.id AS margin_id, m.percent_bp AS margin_bp,
              t.id AS tarif_id, t.rate_bp AS tarif_bp, ${String(Math.trunc(peserta))}::int AS peserta,
              ((now() AT TIME ZONE 'Asia/Jakarta')::date - ${String(Math.trunc(hariLalu))}) AS terbit
         FROM app.corporate_client c
         JOIN app.corporate_member cm ON cm.corporate_client_id = c.id
         JOIN app.account a ON a.id = cm.account_id AND a.email = :'email'
         JOIN app.service_type s ON s.name = :'layanan'
         JOIN app.partner_service_offer o ON o.service_type_id = s.id
         JOIN app.partner p ON p.id = o.partner_id
         JOIN LATERAL (SELECT * FROM app.partner_service_price x WHERE x.partner_service_offer_id = o.id AND x.deleted_at IS NULL
                        ORDER BY x.effective_from DESC LIMIT 1) pr ON true
         JOIN LATERAL (SELECT * FROM app.margin_rule x WHERE x.partner_id = o.partner_id AND x.deleted_at IS NULL
                        AND x.margin_type = 'percent' ORDER BY x.effective_from DESC LIMIT 1) m ON true
         JOIN LATERAL (SELECT * FROM app.tax_rate x WHERE x.deleted_at IS NULL AND x.effective_from <= now()
                        ORDER BY x.effective_from DESC LIMIT 1) t ON true
        WHERE c.nib = :'nib' AND c.deleted_at IS NULL;
     ALTER TABLE f ADD COLUMN satuan bigint, ADD COLUMN margin bigint, ADD COLUMN subtotal bigint, ADD COLUMN pajak bigint,
       ADD COLUMN pajak_rekanan bigint, ADD COLUMN total bigint, ADD COLUMN waktu timestamptz;
     UPDATE f SET margin = floor((harga_rekanan::numeric * margin_bp + 5000) / 10000)::bigint;
     UPDATE f SET satuan = harga_rekanan + margin;
     UPDATE f SET subtotal = satuan * peserta;
     UPDATE f SET pajak_rekanan = floor((harga_rekanan::numeric * peserta * tarif_bp + 5000) / 10000)::bigint,
                  waktu = (terbit + time '10:00') AT TIME ZONE 'Asia/Jakarta';
     -- PPN per pihak dibulatkan sendiri lalu dijumlah (CR-057 Paket 1B, KEPUTUSAN-676), sama dengan mesin harga.
     UPDATE f SET pajak = pajak_rekanan + floor((margin::numeric * peserta * tarif_bp + 5000) / 10000)::bigint;
     UPDATE f SET total = subtotal + pajak;
     INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind,
                                      participant_count)
       SELECT :'pesanan', hr, klien, penawaran, rekanan, 'partner_site', peserta FROM f;
     -- Nomor pesanan (TD-573): created_at bawaan now() = created_at pesanan di transaksi yang sama (CHECK ck_co_number_date).
     INSERT INTO app.corporate_order_number (id, created_by, corporate_order_id, corporate_client_id, order_number)
       SELECT '${uuidv7()}', hr, :'pesanan', klien,
              'PK-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || :'akhiran_pesanan' FROM f;
     INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, to_status, actor_type, actor_account_id,
                                                   correlation_id)
       SELECT '${uuidv7()}', :'pesanan', 1, 'awaiting_payment', 'corporate_admin', hr, '${uuidv7()}' FROM f;
     INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id)
       SELECT :'pesanan', 'awaiting_payment', 1, klien FROM f;
     INSERT INTO app.corporate_order_price_lock
         (id, created_by, corporate_order_id, quote_id, priced_at, partner_service_offer_id, partner_id, service_name,
          partner_name, partner_service_price_id, partner_unit_price_idr, margin_rule_id, margin_type, margin_percent_bp,
          unit_margin_idr, unit_price_idr, min_participants, max_participants, billed_participants, subtotal_idr,
          tax_treatment, tax_rate_id, tax_rate_bp, tax_base_idr, tax_idr, partner_tax_idr, platform_tax_idr, total_idr)
       SELECT '${uuidv7()}', hr, :'pesanan', '${uuidv7()}', waktu, penawaran, rekanan, layanan, nama_rekanan, harga_id,
              harga_rekanan, margin_id, 'percent', margin_bp, margin, satuan, mn, mx, peserta, subtotal, 'taxable', tarif_id,
              tarif_bp, subtotal, pajak, pajak_rekanan, pajak - pajak_rekanan, total FROM f;
     INSERT INTO app.partner_tax_profile (id, partner_id, is_pkp, npwp, effective_from, deleted_at, delete_reason)
       SELECT :'profil_klinik', rekanan, true, '0000000000000000', waktu, now(), 'fixture E2E invoice lampau' FROM f;
     INSERT INTO app.platform_tax_profile (id, is_pkp, npwp, effective_from, deleted_at, delete_reason)
       SELECT :'profil_rs', true, '0000000000000000', waktu, now(), 'fixture E2E invoice lampau' FROM f;
     INSERT INTO app.corporate_fee_tax_treatment (id, fee_kind, tax_treatment, effective_from, deleted_at, delete_reason)
       SELECT :'perlakuan', 'platform_fee', 'taxable', waktu, now(), 'fixture E2E invoice lampau' FROM f;
     INSERT INTO app.corporate_order_tax_lock
         (id, created_by, corporate_order_id, partner_id, partner_tax_profile_id, platform_tax_profile_id,
          platform_fee_tax_treatment_id, partner_is_pkp, platform_is_pkp, partner_tax_treatment, platform_tax_treatment,
          tax_rate_id, tax_rate_bp, partner_tax_base_idr, platform_tax_base_idr, partner_tax_idr, platform_tax_idr)
       SELECT '${uuidv7()}', hr, :'pesanan', rekanan, :'profil_klinik', :'profil_rs', :'perlakuan', true, true, 'taxable',
              'taxable', tarif_id, tarif_bp, harga_rekanan * peserta, margin * peserta, pajak_rekanan, pajak - pajak_rekanan
         FROM f;
     INSERT INTO app.b2b_invoice
         (id, created_by, invoice_number, corporate_client_id, corporate_order_id, issued_at, issue_date, payment_term_days,
          due_date, company_legal_name, company_npwp, company_office_address, bank_name, bank_account_holder,
          bank_account_number, subtotal_idr, tax_treatment, tax_rate_bp, tax_idr, total_idr)
       SELECT :'invoice', hr, 'IV-' || to_char(terbit, 'YYMMDD') || '-' || :'akhiran', klien, :'pesanan', waktu, terbit, 14,
              terbit + 14, legal_name, npwp, office_address, :'bank', :'pemilik', :'rekening', subtotal, 'taxable', tarif_bp,
              pajak, total FROM f;
     INSERT INTO app.b2b_invoice_line (id, created_by, b2b_invoice_id, line_no, description, quantity, unit_price_idr, amount_idr)
       SELECT '${uuidv7()}', hr, :'invoice', 1, layanan, peserta, satuan, subtotal FROM f;
     INSERT INTO app.b2b_invoice_status_event (id, b2b_invoice_id, version, to_status, actor_type, actor_account_id, correlation_id)
       SELECT '${uuidv7()}', :'invoice', 1, 'issued', 'corporate_admin', hr, '${uuidv7()}' FROM f;
     INSERT INTO app.b2b_invoice_state (b2b_invoice_id, status, version, corporate_client_id)
       SELECT :'invoice', 'issued', 1, klien FROM f;
     SELECT i.invoice_number || '|' || i.issue_date || '|' || i.due_date || '|' || i.total_idr || '|' || n.order_number
       FROM app.b2b_invoice i JOIN app.corporate_order_number n ON n.corporate_order_id = i.corporate_order_id
      WHERE i.id = :'invoice';
     COMMIT;`,
    {
      nib,
      email: emailHr,
      layanan: namaLayanan,
      pesanan,
      invoice,
      akhiran,
      akhiran_pesanan: akhiranPesanan,
      profil_klinik: uuidv7(),
      profil_rs: uuidv7(),
      perlakuan: uuidv7(),
      bank: "Bank Uji Sintetis",
      pemilik: "PT Uji Sintetis Ruang Sehat",
      rekening: "0000000000",
    },
  );
  const [nomor = "", terbit = "", jatuhTempo = "", total = "0", nomorPesanan = ""] = keluaran.split("|");
  if (!/^IV-\d{6}-[0-9A-HJKMNP-TV-Z]{6}$/.test(nomor) || !/^PK-\d{6}-[0-9A-HJKMNP-TV-Z]{6}$/.test(nomorPesanan)) {
    throw new Error("fixture invoice lewat jatuh tempo gagal dibuat");
  }
  return { id: invoice, nomor, terbit, jatuhTempo, total: Number(total), nomorPesanan };
}
