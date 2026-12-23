// TD-1205 (KEPUTUSAN-2029; TD-749(c) bagian manual): antrean Keuangan dana pasien yang perlu dikembalikan secara manual
// di Back Office (aplikasi Umum) pada peramban sungguhan. Tiga pesanan pendaftaran klinik sintetis dengan dana yang
// tidak menjadi pembayaran pesanan: nominal berbeda (RF-14), dibayar setelah kedaluwarsa (RF-13), dan pembayaran ganda
// sesudah pesanan dikonfirmasi (RF-12); satu dana yang tertangkap tidak tampil. Keuangan melihat ketiganya terbaru dulu
// beserta referensi pembayaran, nominal yang dikembalikan, dan tagihan bila berbeda; saringan per kasus; tanpa data
// pasien. Verifikator tidak melihat menu dan ditolak API (403).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-refund-pasien.spec.ts` (stack sekali pakai), bukan
// oleh vitest atau scripts/verify.sh. Mode serial. Cuplikan desktop 1440 dan ponsel 390 hanya bila E2E_CUPLIKAN diisi.
// Semua data sintetis (nama, nominal, referensi); bukan transaksi DOKU sungguhan.

import { randomBytes } from "node:crypto";
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { masuk } from "./lib/alur.ts";
import { bff, rc } from "./lib/bff.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin, sql, uuidv7 } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";

test.describe.configure({ mode: "serial" });

const konteks: BrowserContext[] = [];
let keuangan: Page;
let verifikator: Page;

/** Karakter alfabet nomor pesanan dan referensi (tanpa I, L, O, U). */
function kode(n: number): string {
  const alfabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
  return [...randomBytes(n)].map((b) => alfabet.charAt(b & 31)).join("");
}

interface Pesanan {
  readonly nomor: string;
  readonly ref: readonly string[];
}

const PESANAN: Record<"beda" | "terlambat" | "ganda", Pesanan> = {
  beda: { nomor: `RS-270301-${kode(6)}`, ref: [kode(6)] },
  terlambat: { nomor: `RS-270301-${kode(6)}`, ref: [kode(6)] },
  ganda: { nomor: `RS-270301-${kode(6)}`, ref: [kode(6), kode(6)] },
};
const KLINIK = `Klinik Pratama Sehat Bersama ${kode(3)}`;

async function konteksBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

/**
 * Pasien, klinik, layanan, harga rekanan Rp100.000 + margin 10% (Rp110.000), tarif metode fixture (berlaku 2999, tidak
 * pernah ditawarkan), lalu tiga pesanan dengan harga terkunci, percobaan, dan penerimaan dana (superuser, pola
 * apps/rs-backend/tests/payment_refund_queue.rs). Penerimaan dicatat berurutan: RF-14 paling lama, RF-12 paling baru.
 */
function seed(): void {
  const v: Record<string, string> = {
    akun: uuidv7(),
    pasien: uuidv7(),
    penerima: uuidv7(),
    klinik: uuidv7(),
    layanan: uuidv7(),
    tawaran: uuidv7(),
    harga: uuidv7(),
    margin: uuidv7(),
    tarif: uuidv7(),
    nama_klinik: KLINIK,
    kode_layanan: `refund_${kode(6).toLowerCase()}`,
    kode_metode: `VIRTUAL_ACCOUNT_BCA${kode(4)}`,
    subjek: `pasien-refund-${kode(8).toLowerCase()}`,
  };
  let perintah = `
    INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
      VALUES (:'akun', 'patient', 'pasien', :'subjek', :'subjek' || '@example.com', 'active', now());
    INSERT INTO app.patient (id, account_id, processing_status, profile_confirmed_at) VALUES (:'pasien', :'akun', 'normal', now());
    INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex)
      VALUES (:'penerima', :'pasien', true, 'Pasien Sintetis Refund', DATE '1990-01-01', 'female');
    INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone,
                             system_source, lifecycle_status, integration_status, integration_status_changed_at)
      VALUES (:'klinik', :'nama_klinik', :'nama_klinik', 'clinic', 'Jl. Contoh No. 5', 'DKI Jakarta', 'Jakarta Selatan',
              'Asia/Jakarta', 'own_system', 'active', 'active', now());
    INSERT INTO app.service_type (id, code, name) VALUES (:'layanan', :'kode_layanan', 'Pemeriksaan umum');
    INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) VALUES (:'tawaran', :'klinik', :'layanan', true);
    INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from)
      VALUES (:'harga', :'tawaran', 100000, 1, 1, TIMESTAMPTZ '2000-01-01 00:00:00+00');
    INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from)
      VALUES (:'margin', :'klinik', 'percent', 1000, TIMESTAMPTZ '2000-01-01 00:00:00+00');
    INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, charged_to, effective_from)
      VALUES (:'tarif', 'patient', :'kode_metode', 'Fixture', 'none', 'patient', TIMESTAMPTZ '2999-01-01 00:00:00+00');
  `;
  const kasus: { kunci: keyof typeof PESANAN; penerimaan: { hasil: string; nominal: number }[]; akhir: string | null; menit: number }[] = [
    { kunci: "beda", penerimaan: [{ hasil: "amount_mismatch", nominal: 100000 }], akhir: "expired", menit: 30 },
    { kunci: "terlambat", penerimaan: [{ hasil: "late_unavailable", nominal: 110000 }], akhir: "expired", menit: 20 },
    {
      kunci: "ganda",
      penerimaan: [
        { hasil: "captured", nominal: 110000 },
        { hasil: "duplicate", nominal: 110000 },
      ],
      akhir: "confirmed",
      menit: 10,
    },
  ];
  for (const k of kasus) {
    const p = PESANAN[k.kunci];
    const o = `o_${k.kunci}`;
    v[o] = uuidv7();
    v[`n_${k.kunci}`] = p.nomor;
    perintah += `
      INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id)
        VALUES (:'${o}', :'akun', :'n_${k.kunci}', 'clinic_registration', :'pasien', :'penerima', :'klinik', '${uuidv7()}');
      INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
        VALUES ('${uuidv7()}', :'${o}', 'clinic_registration', 1, NULL, 'awaiting_payment', 'patient', :'akun', '${uuidv7()}');
      INSERT INTO app.order_state (patient_order_id, status, version) VALUES (:'${o}', 'awaiting_payment', 1);
    `;
    const terima: string[] = [];
    k.penerimaan.forEach((t, i) => {
      const [kunci, percobaan, penerimaan] = [uuidv7(), uuidv7(), uuidv7()];
      v[`r_${k.kunci}_${String(i)}`] = p.ref[i] ?? kode(6);
      perintah += `
        INSERT INTO app.order_price_lock (id, created_by, patient_order_id, partner_service_price_id, margin_rule_id, margin_type,
            margin_percent_bp, service_partner_total_idr, service_margin_total_idr, service_price_total_idr, shipping_fee_idr,
            payment_method_fee_id, payment_method_code, transaction_fee_idr, expected_partner_share_idr, total_idr)
          VALUES ('${kunci}', :'akun', :'${o}', :'harga', :'margin', 'percent', 1000, 100000, 10000, 110000, 0, :'tarif',
                  :'kode_metode', 0, 100000, 110000);
        INSERT INTO app.payment_attempt (id, created_by, patient_order_id, order_price_lock_id, idempotency_key, gateway_provider,
            gateway_order_ref, payment_method_code, amount_idr, due_minutes, expires_at)
          VALUES ('${percobaan}', :'akun', :'${o}', '${kunci}', '${uuidv7()}', 'doku_simulation',
                  'PP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || :'r_${k.kunci}_${String(i)}',
                  :'kode_metode', 110000, 60, now() + interval '1 hour');
      `;
      terima.push(`
        INSERT INTO app.payment_receipt (id, created_at, payment_attempt_id, patient_order_id, gateway_transaction_ref,
            amount_received_idr, received_at, outcome)
          VALUES ('${penerimaan}', now() - interval '${String(k.menit - i)} minutes', '${percobaan}', :'${o}',
                  'TRX-' || :'r_${k.kunci}_${String(i)}', ${String(t.nominal)}, now() - interval '${String(k.menit - i)} minutes', '${t.hasil}');
        ${t.hasil === "captured" ? `INSERT INTO app.payment_capture (id, patient_order_id, payment_receipt_id, payment_attempt_id, amount_idr) VALUES ('${uuidv7()}', :'${o}', '${penerimaan}', '${percobaan}', ${String(t.nominal)});` : ""}
      `);
    });
    // Status akhir sesudah semua percobaan dibuat (percobaan hanya untuk pesanan Menunggu pembayaran).
    perintah += terima[0] ?? "";
    if (k.akhir !== null) {
      perintah += `
        INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, correlation_id, reason_code)
          VALUES ('${uuidv7()}', :'${o}', 'clinic_registration', 2, 'awaiting_payment', '${k.akhir}', 'system', '${uuidv7()}',
                  ${k.akhir === "expired" ? (k.kunci === "beda" ? "'amount_mismatch'" : "'pb_07_elapsed'") : "NULL"});
        UPDATE app.order_state SET status = '${k.akhir}', version = 2, updated_at = now() WHERE patient_order_id = :'${o}';
      `;
    }
    perintah += terima.slice(1).join("");
  }
  sql(E2E.dbSuperuser(), perintah, v);
}

function refPenuh(p: Pesanan, i = 0): RegExp {
  return new RegExp(`^PP-\\d{6}-${p.ref[i] ?? ""}$`);
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  seed();
  const [f, v] = [await buatAdmin("keuangan-refund", ["finance"]), await buatAdmin("verifikator-refund", ["verifier"])];
  keuangan = await konteksBaru(browser);
  await masuk(keuangan, E2E.backoffice(), f.akun);
  verifikator = await konteksBaru(browser);
  await masuk(verifikator, E2E.backoffice(), v.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("RP-1: menu Refund pasien manual di aplikasi Umum untuk Keuangan; antrean RF-12, RF-13, RF-14 terbaru dulu", async () => {
  await keuangan.goto(`${E2E.backoffice()}/aplikasi/umum`);
  const nav = keuangan.getByRole("navigation", { name: "Menu" });
  const tautan = nav.locator('a[href="/refund-pasien"]');
  await expect(tautan).toHaveCount(1);
  if (!(await tautan.isVisible())) await nav.getByRole("button", { name: /^Lainnya/ }).click();
  await expect(tautan).toBeVisible();
  await tautan.click();
  await expect(keuangan.getByRole("heading", { level: 1, name: "Refund pasien manual" })).toBeVisible();
  const tabel = keuangan.getByRole("table", { name: "Dana pasien yang perlu dikembalikan, terbaru di atas" });
  await expect(tabel).toBeVisible();
  const baris = tabel.getByRole("row").filter({ hasText: KLINIK });
  await expect(baris).toHaveCount(3);
  // Terbaru dulu: pembayaran ganda, dibayar setelah kedaluwarsa, nominal berbeda.
  await expect(baris.nth(0)).toContainText("Pembayaran ganda");
  await expect(baris.nth(0)).toContainText(PESANAN.ganda.nomor);
  await expect(baris.nth(0)).toContainText("Status pesanan: Terkonfirmasi");
  await expect(baris.nth(0).getByText(refPenuh(PESANAN.ganda, 1))).toBeVisible();
  await expect(baris.nth(1)).toContainText("Dibayar setelah kedaluwarsa");
  await expect(baris.nth(1)).toContainText("Status pesanan: Kedaluwarsa");
  await expect(baris.nth(1)).toContainText("Rp110.000");
  await expect(baris.nth(2)).toContainText("Nominal berbeda");
  await expect(baris.nth(2)).toContainText(PESANAN.beda.nomor);
  await expect(baris.nth(2)).toContainText("Rp100.000");
  await expect(baris.nth(2)).toContainText("Tagihan Rp110.000");
  await expect(baris.nth(2).getByText(refPenuh(PESANAN.beda))).toBeVisible();
  // Dana yang tertangkap (pembayaran pertama pesanan ganda) tidak tampil; tanpa data pasien.
  await expect(tabel.getByText(refPenuh(PESANAN.ganda, 0))).toHaveCount(0);
  await expect(keuangan.getByText("Pasien Sintetis Refund")).toHaveCount(0);
  await expect(keuangan.getByText("Mode simulasi")).toBeVisible();
  await cuplik(keuangan, "refund-pasien-01-antrean");
});

test("RP-2: saringan Nominal berbeda hanya menampilkan RF-14", async () => {
  await keuangan.getByRole("button", { name: "Nominal berbeda" }).click();
  await expect(keuangan.getByRole("button", { name: "Nominal berbeda" })).toHaveAttribute("aria-pressed", "true");
  const tabel = keuangan.getByRole("table", { name: "Dana pasien yang perlu dikembalikan, terbaru di atas" });
  await expect(tabel.getByRole("row").filter({ hasText: KLINIK })).toHaveCount(1);
  await expect(tabel).toContainText(PESANAN.beda.nomor);
  await expect(tabel).not.toContainText(PESANAN.terlambat.nomor);
  await cuplik(keuangan, "refund-pasien-02-saringan");
});

test("RP-3: Verifikator tidak melihat menu dan API menolak 403", async () => {
  await verifikator.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await expect(verifikator.getByRole("navigation", { name: "Menu" }).locator('a[href="/refund-pasien"]')).toHaveCount(0);
  const r = await bff(verifikator, "GET", "/backoffice/v1/patient-refund-queue");
  expect(r.status).toBe(403);
  expect(rc(r.teks)).toBe(RC.tidakDiizinkan);
  await verifikator.goto(`${E2E.backoffice()}/refund-pasien`);
  await expect(verifikator.getByText("Menu ini hanya untuk sub-peran Keuangan.")).toBeVisible();
});
