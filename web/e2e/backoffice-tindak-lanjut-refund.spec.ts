// TD-2060 (layar di atas TD-1942; US-808 AC2-AC5; AB-32, AB-34, AB-35): Keuangan menindaklanjuti refund pasien dan
// kewajiban rekanan di Back Office (aplikasi Umum) pada peramban sungguhan, desktop 1440 dan ponsel 390.
//
// Empat pesanan pendaftaran klinik sintetis yang dibatalkan rekanan (RF-05, penyebab rekanan), masing-masing dengan
// refund dan kewajiban rekanan Terbuka:
//   GAGAL     refund Gagal (pernah dikirim, ditolak penyedia) -> Kirim ulang;
//   CEK       refund Perlu dicek, belum pernah dikirim        -> Catat transfer manual (happy path);
//   CEK_BALAP refund Perlu dicek, belum pernah dikirim        -> dicatat Keuangan lain lebih dulu, layar menjawab 3005;
//   TERKIRIM  refund Perlu dicek, sudah pernah dikirim       -> tanpa tombol; API menolak transfer manual 3232.
// Negatif: nominal berbeda ditolak API (422 amount_mismatch), rujukan mirip nomor rekening ditolak layar tanpa
// permintaan ke API, 3005 saat status sudah berubah, 3232 untuk refund yang pernah dikirim. Verifikator tidak melihat
// menu, halaman server tidak merender data, dan API menolak 403.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-tindak-lanjut-refund.spec.ts` (stack sekali pakai),
// bukan oleh vitest atau scripts/verify.sh. Mode serial. Cuplikan desktop 1440 dan ponsel 390 hanya bila E2E_CUPLIKAN
// diisi. Semua data sintetis (nama, nominal, referensi); bukan transaksi DOKU sungguhan. Nilai rujukan dan nominal
// tidak pernah dicetak ke konsol.

import { randomBytes } from "node:crypto";
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { masuk } from "./lib/alur.ts";
import { bff, rc } from "./lib/bff.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin, sql, uuidv7 } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";

test.describe.configure({ mode: "serial" });

const PONSEL = { width: 390, height: 844 } as const;
const DESKTOP = { width: 1440, height: 900 } as const;
const konteks: BrowserContext[] = [];
let keuangan: Page;
let keuangan2: Page;
let verifikator: Page;

/** Karakter alfabet nomor pesanan dan referensi (tanpa I, L, O, U). */
function kode(n: number): string {
  const alfabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
  return [...randomBytes(n)].map((b) => alfabet.charAt(b & 31)).join("");
}

type Kunci = "gagal" | "cek" | "cekbalap" | "terkirim";
const KUNCI: readonly Kunci[] = ["gagal", "cek", "cekbalap", "terkirim"];

interface Kasus {
  readonly nomor: string;
  readonly ref: string;
  readonly refund: string;
  readonly kewajiban: string;
}

const KASUS: Record<Kunci, Kasus> = Object.fromEntries(
  KUNCI.map((k) => [k, { nomor: `RS-270301-${kode(6)}`, ref: kode(6), refund: uuidv7(), kewajiban: uuidv7() }]),
) as Record<Kunci, Kasus>;
const KLINIK = `Klinik Pratama Sentosa Raya ${kode(3)}`;
const REF_TRANSFER = `TRF-270305-${kode(4)}`;
const REF_PELUNASAN = `PLN-270310-${kode(4)}`;
/** Harga layanan Rp100.000 + margin 10% = Rp110.000 dibayar; refund RF-05 seluruh pembayaran; kewajiban rekanan Rp100.000. */
const DIBAYAR = 110000;
const KEWAJIBAN = 100000;

async function konteksBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: DESKTOP });
  konteks.push(k);
  return k.newPage();
}

/**
 * Pasien, klinik, layanan, harga + margin, tarif metode fixture (berlaku 2999, tidak pernah ditawarkan), lalu empat
 * pesanan dibayar (penerimaan `captured`) yang dibatalkan rekanan, refund RF-05 dan kewajiban rekanan Terbuka masing-
 * masing (superuser, pola web/e2e/backoffice-refund-pasien.spec.ts dan apps/rs-backend/tests/payment_refund_finance.rs).
 * Refund dibuat berurutan GAGAL paling lama sampai TERKIRIM paling baru; status akhir lewat riwayat yang sah (DB
 * menegakkan rantai transisi dan aturan "kirim" hanya saat Diproses).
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
    kode_layanan: `tlr_${kode(6).toLowerCase()}`,
    kode_metode: `VIRTUAL_ACCOUNT_BCA${kode(4)}`,
    subjek: `pasien-tlr-${kode(8).toLowerCase()}`,
  };
  let perintah = `
    BEGIN;
    INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
      VALUES (:'akun', 'patient', 'pasien', :'subjek', :'subjek' || '@example.com', 'active', now());
    INSERT INTO app.patient (id, account_id, processing_status, profile_confirmed_at) VALUES (:'pasien', :'akun', 'normal', now());
    INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex)
      VALUES (:'penerima', :'pasien', true, 'Pasien Sintetis Tindak Lanjut', DATE '1990-01-01', 'female');
    INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone,
                             system_source, lifecycle_status, integration_status, integration_status_changed_at)
      VALUES (:'klinik', :'nama_klinik', :'nama_klinik', 'clinic', 'Jl. Contoh No. 7', 'DKI Jakarta', 'Jakarta Timur',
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
  KUNCI.forEach((k, urut) => {
    const c = KASUS[k];
    const menit = String(40 - urut * 10);
    const [o, kunci, percobaan, penerimaan] = [`o_${k}`, uuidv7(), uuidv7(), uuidv7()];
    v[o] = uuidv7();
    v[`n_${k}`] = c.nomor;
    v[`r_${k}`] = c.ref;
    v[`rf_${k}`] = c.refund;
    v[`kw_${k}`] = c.kewajiban;
    const kirim = k === "gagal" || k === "terkirim";
    const akhir = k === "gagal" ? "failed" : "needs_review";
    const alasan = k === "gagal" ? "provider_rejected" : "pb_19_elapsed";
    perintah += `
      INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id)
        VALUES (:'${o}', :'akun', :'n_${k}', 'clinic_registration', :'pasien', :'penerima', :'klinik', '${uuidv7()}');
      INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
        VALUES ('${uuidv7()}', :'${o}', 'clinic_registration', 1, NULL, 'awaiting_payment', 'patient', :'akun', '${uuidv7()}');
      INSERT INTO app.order_state (patient_order_id, status, version) VALUES (:'${o}', 'awaiting_payment', 1);
      INSERT INTO app.order_price_lock (id, created_by, patient_order_id, partner_service_price_id, margin_rule_id, margin_type,
          margin_percent_bp, service_partner_total_idr, service_margin_total_idr, service_price_total_idr, shipping_fee_idr,
          payment_method_fee_id, payment_method_code, transaction_fee_idr, expected_partner_share_idr, total_idr)
        VALUES ('${kunci}', :'akun', :'${o}', :'harga', :'margin', 'percent', 1000, 100000, 10000, ${String(DIBAYAR)}, 0, :'tarif',
                :'kode_metode', 0, 100000, ${String(DIBAYAR)});
      INSERT INTO app.payment_attempt (id, created_by, patient_order_id, order_price_lock_id, idempotency_key, gateway_provider,
          gateway_order_ref, payment_method_code, amount_idr, due_minutes, expires_at)
        VALUES ('${percobaan}', :'akun', :'${o}', '${kunci}', '${uuidv7()}', 'doku_simulation',
                'PP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || :'r_${k}',
                :'kode_metode', ${String(DIBAYAR)}, 60, now() + interval '1 hour');
      INSERT INTO app.payment_receipt (id, created_at, payment_attempt_id, patient_order_id, gateway_transaction_ref,
          amount_received_idr, received_at, outcome)
        VALUES ('${penerimaan}', now() - interval '2 hours', '${percobaan}', :'${o}', 'TRX-' || :'r_${k}', ${String(DIBAYAR)},
                now() - interval '2 hours', 'captured');
      INSERT INTO app.payment_capture (id, patient_order_id, payment_receipt_id, payment_attempt_id, amount_idr)
        VALUES ('${uuidv7()}', :'${o}', '${penerimaan}', '${percobaan}', ${String(DIBAYAR)});
      INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, correlation_id)
        VALUES ('${uuidv7()}', :'${o}', 'clinic_registration', 2, 'awaiting_payment', 'confirmed', 'system', '${uuidv7()}');
      UPDATE app.order_state SET status = 'confirmed', version = 2, updated_at = now() WHERE patient_order_id = :'${o}';
      INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_partner_id,
          correlation_id, reason_code)
        VALUES ('${uuidv7()}', :'${o}', 'clinic_registration', 3, 'confirmed', 'cancelled_by_partner', 'partner_system', :'klinik',
                '${uuidv7()}', 'partner_cancelled');
      UPDATE app.order_state SET status = 'cancelled_by_partner', version = 3, updated_at = now() WHERE patient_order_id = :'${o}';
      INSERT INTO app.refund (id, created_at, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
        VALUES (:'rf_${k}', now() - interval '${menit} minutes', :'${o}', '${penerimaan}', '${percobaan}', 'rf_05', 'partner_cause', ${String(DIBAYAR)});
      INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, actor_type, correlation_id)
        VALUES ('${uuidv7()}', :'rf_${k}', 1, NULL, 'processing', 'system', '${uuidv7()}');
      INSERT INTO app.refund_state (refund_id, status, version) VALUES (:'rf_${k}', 'processing', 1);
      ${
        kirim
          ? `INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, round_version, phase, outcome) VALUES ('${uuidv7()}', :'rf_${k}', 1, 1, 'dispatch', 'unknown');`
          : ""
      }
      ${
        k === "gagal"
          ? `INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, round_version, phase, outcome, error_code)
               VALUES ('${uuidv7()}', :'rf_${k}', 2, 1, 'result', 'failed', 'provider_rejected');`
          : ""
      }
      INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, reason_code, actor_type, correlation_id)
        VALUES ('${uuidv7()}', :'rf_${k}', 2, 'processing', '${akhir}', '${alasan}', 'system', '${uuidv7()}');
      UPDATE app.refund_state SET status = '${akhir}', version = 2, updated_at = now() WHERE refund_id = :'rf_${k}';
      INSERT INTO app.partner_obligation (id, created_at, refund_id, partner_id, liability_group, amount_idr)
        VALUES (:'kw_${k}', now() - interval '${menit} minutes', :'rf_${k}', :'klinik', 'partner_cause', ${String(KEWAJIBAN)});
      INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, actor_type, correlation_id)
        VALUES ('${uuidv7()}', :'kw_${k}', 1, NULL, 'open', 'system', '${uuidv7()}');
      INSERT INTO app.partner_obligation_state (partner_obligation_id, status, version) VALUES (:'kw_${k}', 'open', 1);
    `;
  });
  perintah += "COMMIT;";
  sql(E2E.dbSuperuser(), perintah, v);
}

function statusRefund(id: string): string {
  return sql(E2E.dbSuperuser(), "SELECT status FROM app.refund_state WHERE refund_id = :'id';", { id });
}

/** Tabel refund dan baris milik klinik uji (tabel bisa memuat refund lain dari fixture lain). */
function barisRefund(p: Page) {
  return p.getByRole("table", { name: "Refund yang perlu ditindaklanjuti, paling lama di atas" }).getByRole("row").filter({ hasText: KLINIK });
}

function barisKewajiban(p: Page, nama: string) {
  return p.getByRole("table", { name: nama }).getByRole("row").filter({ hasText: KLINIK });
}

/** Tidak ada gulir mendatar seluruh halaman di ponsel (pola backoffice-ponsel-lebar.spec.ts). */
async function tanpaGulirSamping(p: Page): Promise<void> {
  const lebar = await p.evaluate(() => ({ dok: document.documentElement.scrollWidth, layar: window.innerWidth }));
  expect(lebar.dok).toBeLessThanOrEqual(lebar.layar);
}

/** Tombol berada utuh di dalam layar ponsel (kolom Aksi tidak terpotong). */
async function utuhDiLayar(p: Page, nama: string): Promise<void> {
  const kotak = await p.getByRole("button", { name: nama }).boundingBox();
  expect(kotak).not.toBeNull();
  if (kotak === null) return;
  expect(kotak.x).toBeGreaterThanOrEqual(0);
  expect(kotak.x + kotak.width).toBeLessThanOrEqual(PONSEL.width);
}

async function bukaMenu(p: Page, href: string): Promise<void> {
  await p.goto(`${E2E.backoffice()}/aplikasi/umum`);
  const nav = p.getByRole("navigation", { name: "Menu" });
  const tautan = nav.locator(`a[href="${href}"]`);
  await expect(tautan).toHaveCount(1);
  if (!(await tautan.isVisible())) await nav.getByRole("button", { name: /^Lainnya/ }).click();
  await expect(tautan).toBeVisible();
  await tautan.click();
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  seed();
  const [f, f2, v] = [
    await buatAdmin("keuangan-tlr", ["finance"]),
    await buatAdmin("keuangan2-tlr", ["finance"]),
    await buatAdmin("verifikator-tlr", ["verifier"]),
  ];
  keuangan = await konteksBaru(browser);
  await masuk(keuangan, E2E.backoffice(), f.akun);
  keuangan2 = await konteksBaru(browser);
  await masuk(keuangan2, E2E.backoffice(), f2.akun);
  verifikator = await konteksBaru(browser);
  await masuk(verifikator, E2E.backoffice(), v.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("TLR-1: menu Tindak lanjut refund di aplikasi Umum; empat refund paling lama dulu dengan aksi yang sah", async () => {
  await bukaMenu(keuangan, "/refund-tindak-lanjut");
  await expect(keuangan.getByRole("heading", { level: 1, name: "Tindak lanjut refund" })).toBeVisible();
  const baris = barisRefund(keuangan);
  await expect(baris).toHaveCount(4);
  await expect(baris.nth(0)).toContainText(KASUS.gagal.nomor);
  await expect(baris.nth(0)).toContainText("RF-05 · Dibatalkan rekanan");
  await expect(baris.nth(0)).toContainText("Gagal");
  await expect(baris.nth(0)).toContainText("Kewajiban rekanan Rp100.000 · Terbuka");
  await expect(baris.nth(0).getByRole("button", { name: `Kirim ulang refund ${KASUS.gagal.nomor}` })).toBeVisible();
  await expect(baris.nth(1)).toContainText(KASUS.cek.nomor);
  await expect(baris.nth(1)).toContainText("Perlu dicek");
  await expect(baris.nth(1).getByRole("button", { name: `Catat transfer manual refund ${KASUS.cek.nomor}` })).toBeVisible();
  await expect(baris.nth(3)).toContainText(KASUS.terkirim.nomor);
  await expect(baris.nth(3)).toContainText("Sudah dikirim ke payment gateway");
  await expect(baris.nth(3).getByRole("button")).toHaveCount(0);
  // Tanpa data pasien.
  await expect(keuangan.getByText("Pasien Sintetis Tindak Lanjut")).toHaveCount(0);
  await expect(keuangan.getByText("Mode simulasi")).toBeVisible();
  await cuplik(keuangan, "tlr-01-daftar-refund");
});

test("TLR-2 (negatif API): 3232 untuk refund yang pernah dikirim, 422 amount_mismatch untuk nominal berbeda; tanpa efek", async () => {
  const kirim = await bff(keuangan, "POST", `/backoffice/v1/refunds/${KASUS.terkirim.refund}/manual-transfer`, {
    evidence_reference: REF_TRANSFER,
    transferred_amount_idr: DIBAYAR,
  });
  expect(kirim.status).toBe(409);
  expect(rc(kirim.teks)).toBe(RC.refundSudahDikirimPenyedia);
  const beda = await bff(keuangan, "POST", `/backoffice/v1/refunds/${KASUS.cek.refund}/manual-transfer`, {
    evidence_reference: REF_TRANSFER,
    transferred_amount_idr: DIBAYAR - 1000,
  });
  expect(beda.status).toBe(422);
  expect(rc(beda.teks)).toBe(RC.dataTidakValid);
  const isian = (JSON.parse(beda.teks) as { metadata?: { errors?: { field: string; code: string }[] } }).metadata?.errors ?? [];
  expect(isian.map((e) => `${e.field}:${e.code}`)).toEqual(["transferred_amount_idr:amount_mismatch"]);
  expect(statusRefund(KASUS.terkirim.refund)).toBe("needs_review");
  expect(statusRefund(KASUS.cek.refund)).toBe("needs_review");
});

test("TLR-3: Kirim ulang refund Gagal lewat konfirmasi; refund kembali Diproses dan keluar dari antrean", async () => {
  await keuangan.getByRole("button", { name: `Kirim ulang refund ${KASUS.gagal.nomor}` }).click();
  const dialog = keuangan.getByRole("alertdialog", { name: `Kirim ulang refund ${KASUS.gagal.nomor}?` });
  await expect(dialog).toBeVisible();
  await cuplik(keuangan, "tlr-02-dialog-kirim-ulang");
  await dialog.getByRole("button", { name: "Kirim ulang" }).click();
  await expect(keuangan.getByText(`Refund ${KASUS.gagal.nomor} dikirim ulang ke payment gateway dan kembali Diproses.`)).toBeVisible();
  await expect(barisRefund(keuangan)).toHaveCount(3);
  // Pekerja refund boleh langsung mengirimnya lagi ke penyedia simulasi; yang pasti refund tidak lagi Gagal.
  expect(statusRefund(KASUS.gagal.refund)).not.toBe("failed");
});

test("TLR-4 (negatif layar): rujukan mirip nomor rekening ditolak tanpa permintaan ke API; lalu transfer manual tercatat", async () => {
  const kiriman: string[] = [];
  const catat = (r: { url: () => string; method: () => string }) => {
    if (r.method() === "POST" && r.url().includes("/manual-transfer")) kiriman.push(r.url());
  };
  keuangan.on("request", catat);
  await keuangan.getByRole("button", { name: `Catat transfer manual refund ${KASUS.cek.nomor}` }).click();
  const dialog = keuangan.getByRole("dialog", { name: "Catat transfer manual" });
  await expect(dialog.getByLabel("Nominal ditransfer")).toHaveValue("Rp110.000");
  await expect(dialog.getByLabel("Nominal ditransfer")).toHaveAttribute("readonly", "");
  const isian = dialog.getByLabel("Nomor referensi transfer");
  await isian.fill("001234567890");
  await dialog.getByRole("button", { name: "Catat transfer" }).click();
  await expect(dialog.getByText("Tulis nomor referensi transfer, bukan nomor rekening.", { exact: false })).toBeVisible();
  await expect(isian).toHaveAttribute("aria-invalid", "true");
  await cuplik(keuangan, "tlr-03-dialog-transfer-galat");
  expect(kiriman).toEqual([]);
  await isian.fill(REF_TRANSFER);
  await dialog.getByRole("button", { name: "Catat transfer" }).click();
  await expect(keuangan.getByText(`Transfer manual refund ${KASUS.cek.nomor} tercatat. Refund Berhasil dan pasien diberi tahu.`)).toBeVisible();
  keuangan.off("request", catat);
  expect(kiriman).toHaveLength(1);
  await expect(barisRefund(keuangan)).toHaveCount(2);
  expect(statusRefund(KASUS.cek.refund)).toBe("succeeded");
  // Rujukan tersimpan di riwayat status (bukan di log); dibandingkan di DB tanpa dicetak.
  expect(
    sql(
      E2E.dbSuperuser(),
      "SELECT count(*) FROM app.refund_status_event WHERE refund_id = :'id' AND reason_code = 'finance_manual_transfer' AND evidence_reference = :'ref';",
      { id: KASUS.cek.refund, ref: REF_TRANSFER },
    ),
  ).toBe("1");
});

test("TLR-5 (negatif 3005): refund yang sudah dicatat Keuangan lain menjawab Status sudah berubah dan daftar dimuat ulang", async () => {
  await keuangan.getByRole("button", { name: `Catat transfer manual refund ${KASUS.cekbalap.nomor}` }).click();
  const dialog = keuangan.getByRole("dialog", { name: "Catat transfer manual" });
  await dialog.getByLabel("Nomor referensi transfer").fill(`${REF_TRANSFER}A`);
  await keuangan2.goto(`${E2E.backoffice()}/refund-tindak-lanjut`);
  const lain = await bff(keuangan2, "POST", `/backoffice/v1/refunds/${KASUS.cekbalap.refund}/manual-transfer`, {
    evidence_reference: `${REF_TRANSFER}B`,
    transferred_amount_idr: DIBAYAR,
  });
  expect(lain.status).toBe(200);
  await dialog.getByRole("button", { name: "Catat transfer" }).click();
  await expect(dialog.getByText("Status sudah berubah")).toBeVisible();
  await dialog.getByRole("button", { name: "Batal" }).click();
  await expect(barisRefund(keuangan)).toHaveCount(1);
});

test("TLR-6: kewajiban rekanan Terbuka; Tandai lunas dengan rujukan bukti; tampil di Selesai", async () => {
  await bukaMenu(keuangan, "/kewajiban-rekanan");
  await expect(keuangan.getByRole("heading", { level: 1, name: "Kewajiban rekanan" })).toBeVisible();
  const terbuka = barisKewajiban(keuangan, "Kewajiban rekanan terbuka, paling lama di atas");
  await expect(terbuka).toHaveCount(4);
  await expect(terbuka.nth(0)).toContainText(KASUS.gagal.nomor);
  await expect(terbuka.nth(0)).toContainText("Penyebab rekanan");
  await expect(terbuka.nth(0)).toContainText("Rp100.000");
  await cuplik(keuangan, "tlr-04-kewajiban-terbuka");
  await terbuka
    .nth(1)
    .getByRole("button", { name: `Tandai lunas kewajiban ${KLINIK} ${KASUS.cek.nomor}` })
    .click();
  const dialog = keuangan.getByRole("dialog", { name: "Tandai kewajiban lunas" });
  await dialog.getByLabel("Rujukan bukti pelunasan").fill(REF_PELUNASAN);
  await cuplik(keuangan, "tlr-05-dialog-tandai-lunas");
  await dialog.getByRole("button", { name: "Tandai lunas" }).click();
  await expect(keuangan.getByText(`Kewajiban ${KLINIK} untuk ${KASUS.cek.nomor} Selesai.`)).toBeVisible();
  await expect(terbuka).toHaveCount(3);
  await keuangan.getByRole("button", { name: "Selesai", exact: true }).click();
  const selesai = barisKewajiban(keuangan, "Kewajiban rekanan selesai, paling lama di atas");
  await expect(selesai).toHaveCount(1);
  await expect(selesai.nth(0)).toContainText(KASUS.cek.nomor);
  await expect(selesai.nth(0).getByText(REF_PELUNASAN).first()).toBeAttached();
  await expect(selesai.nth(0).getByRole("button")).toHaveCount(0);
  await cuplik(keuangan, "tlr-06-kewajiban-selesai");
});

test("TLR-7: ponsel 390 px tanpa gulir samping; status dan tombol aksi utuh di layar", async () => {
  await keuangan.setViewportSize(PONSEL);
  await keuangan.goto(`${E2E.backoffice()}/refund-tindak-lanjut`);
  await expect(barisRefund(keuangan)).toHaveCount(1);
  await tanpaGulirSamping(keuangan);
  await expect(barisRefund(keuangan).nth(0)).toContainText("Perlu dicek");
  await keuangan.goto(`${E2E.backoffice()}/kewajiban-rekanan`);
  await expect(barisKewajiban(keuangan, "Kewajiban rekanan terbuka, paling lama di atas")).toHaveCount(3);
  await tanpaGulirSamping(keuangan);
  await utuhDiLayar(keuangan, `Tandai lunas kewajiban ${KLINIK} ${KASUS.gagal.nomor}`);
  await keuangan.getByRole("button", { name: `Tandai lunas kewajiban ${KLINIK} ${KASUS.gagal.nomor}` }).click();
  const dialog = keuangan.getByRole("dialog", { name: "Tandai kewajiban lunas" });
  await expect(dialog).toBeVisible();
  await tanpaGulirSamping(keuangan);
  await dialog.getByRole("button", { name: "Batal" }).click();
  await keuangan.setViewportSize(DESKTOP);
});

test("TLR-8: Verifikator tidak melihat menu, halaman tidak merender data, dan API menolak 403", async () => {
  await verifikator.goto(`${E2E.backoffice()}/aplikasi/umum`);
  const nav = verifikator.getByRole("navigation", { name: "Menu" });
  await expect(nav.locator('a[href="/refund-tindak-lanjut"]')).toHaveCount(0);
  await expect(nav.locator('a[href="/kewajiban-rekanan"]')).toHaveCount(0);
  for (const jalur of ["/backoffice/v1/refunds", "/backoffice/v1/partner-obligations"]) {
    const r = await bff(verifikator, "GET", jalur);
    expect(r.status).toBe(403);
    expect(rc(r.teks)).toBe(RC.tidakDiizinkan);
  }
  const tulis = await bff(verifikator, "POST", `/backoffice/v1/partner-obligations/${KASUS.terkirim.kewajiban}/settlement`, {
    evidence_reference: REF_PELUNASAN,
  });
  expect(tulis.status).toBe(403);
  for (const jalur of ["/refund-tindak-lanjut", "/kewajiban-rekanan"]) {
    await verifikator.goto(`${E2E.backoffice()}${jalur}`);
    await expect(verifikator.getByText("Menu ini hanya untuk sub-peran Keuangan.")).toBeVisible();
    await expect(verifikator.getByRole("table")).toHaveCount(0);
  }
  await cuplik(verifikator, "tlr-07-bukan-keuangan");
});
