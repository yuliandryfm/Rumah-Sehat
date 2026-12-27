// US-811 AC1 dan AC3 (bagian pasien): laporan transaksi pasien Keuangan di Back Office (aplikasi Umum) pada peramban
// sungguhan. Satu klinik sintetis dengan tiga pesanan terbayar (pendaftaran klinik QRIS dengan MDR, pendaftaran lab
// virtual account dengan biaya transaksi lalu dibatalkan pasien, dan pendaftaran klinik yang percobaan pertamanya tidak
// dibayar dengan harga terkunci lain) dan satu pesanan kedaluwarsa tanpa pembayaran. Keuangan melihat transaksi terbaru
// dulu dengan komponen harga dari harga terkunci percobaan yang dibayar, ringkasan seluruh hasil, saringan jenis, galat
// periode di layar, dan mengekspor CSV (tercatat E-12 tanpa isi baris). Super Admin membaca tetapi ekspor ditolak;
// Verifikator tidak melihat menu dan API menolak (403). LT-5 (TD-1626): pola tabel ringkas ponsel 390 px.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-laporan-transaksi.spec.ts` (stack sekali pakai),
// bukan oleh vitest atau skrip verifikasi penuh. Mode serial. Cuplikan desktop 1440 dan ponsel 390 hanya bila
// E2E_CUPLIKAN diisi. Semua data sintetis (nama, nominal, referensi); bukan transaksi DOKU sungguhan.

import { randomBytes } from "node:crypto";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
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
let superAdmin: Page;
let verifikator: Page;
let idKeuangan = "";

/** Karakter alfabet nomor pesanan (tanpa I, L, O, U). */
function kode(n: number): string {
  const alfabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
  return [...randomBytes(n)].map((b) => alfabet.charAt(b & 31)).join("");
}

const KLINIK = `Klinik Pratama Laporan ${kode(3)}`;
const NOMOR = { a: `RS-270301-${kode(6)}`, b: `RS-270301-${kode(6)}`, c: `RS-270301-${kode(6)}`, d: `RS-270301-${kode(6)}` };

async function konteksBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta", acceptDownloads: true });
  konteks.push(k);
  return k.newPage();
}

interface Pesanan {
  readonly nomor: string;
  readonly jenis: "clinic_registration" | "lab_registration";
  readonly rekanan: number;
  readonly margin: number;
  readonly biaya: number;
  readonly mdr: number | null;
  readonly menitLalu: number;
  readonly akhir: "confirmed" | "cancelled_by_patient";
  /** Total harga terkunci percobaan pertama yang tidak dibayar. */
  readonly percobaanAwal?: number;
}

/** Tarif metode (berlaku tahun 2999: tidak pernah ditawarkan) untuk satu harga terkunci. */
function tarif(qris: boolean, i: number): { id: string; kode: string; sql: string } {
  const id = uuidv7();
  const metode = qris ? "QRIS" : `VIRTUAL_ACCOUNT_BCA${kode(4)}`;
  const detik = String(Math.floor(Math.random() * 900_000) + i);
  const isi = qris ? "'percent', 70, 'partner_share'" : "'none', NULL, 'patient'";
  return {
    id,
    kode: metode,
    sql: `INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, percent_bp, charged_to, effective_from)
            VALUES ('${id}', 'patient', '${metode}', 'Fixture', ${isi}, TIMESTAMPTZ '2999-01-01 00:00:00+00' + interval '${detik} seconds');`,
  };
}

/**
 * Pasien, klinik, layanan, harga rekanan dan margin, lalu pesanan dengan harga terkunci, percobaan, penerimaan, tangkapan,
 * dan konfirmasi sistem (`payment_captured`) pada `menitLalu` (superuser, pola apps/rs-backend/tests/payment_transaction_report.rs).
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
    nama_klinik: KLINIK,
    kode_layanan: `laporan_${kode(6).toLowerCase()}`,
    subjek: `pasien-laporan-${kode(8).toLowerCase()}`,
  };
  let perintah = `
    INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
      VALUES (:'akun', 'patient', 'pasien', :'subjek', :'subjek' || '@example.com', 'active', now());
    INSERT INTO app.patient (id, account_id, processing_status, profile_confirmed_at) VALUES (:'pasien', :'akun', 'normal', now());
    INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex)
      VALUES (:'penerima', :'pasien', true, 'Pasien Sintetis Laporan', DATE '1990-01-01', 'female');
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
  `;
  const pesanan: Pesanan[] = [
    { nomor: NOMOR.a, jenis: "clinic_registration", rekanan: 100000, margin: 10000, biaya: 0, mdr: 700, menitLalu: 10, akhir: "confirmed" },
    { nomor: NOMOR.b, jenis: "lab_registration", rekanan: 200000, margin: 20000, biaya: 4440, mdr: null, menitLalu: 20, akhir: "cancelled_by_patient" },
    { nomor: NOMOR.c, jenis: "clinic_registration", rekanan: 100000, margin: 10000, biaya: 0, mdr: 700, menitLalu: 30, akhir: "confirmed", percobaanAwal: 99000 },
  ];
  let urut = 0;
  const kunci = (o: string, qris: boolean, rekanan: number, margin: number, biaya: number, mdr: number | null) => {
    urut += 1;
    const t = tarif(qris, urut);
    const [lock, percobaan] = [uuidv7(), uuidv7()];
    return {
      lock,
      percobaan,
      total: rekanan + margin + biaya,
      sql: `${t.sql}
        INSERT INTO app.order_price_lock (id, created_by, patient_order_id, partner_service_price_id, margin_rule_id, margin_type,
            margin_percent_bp, service_partner_total_idr, service_margin_total_idr, service_price_total_idr, shipping_fee_idr,
            payment_method_fee_id, payment_method_code, transaction_fee_idr, expected_mdr_idr, expected_partner_share_idr, total_idr)
          VALUES ('${lock}', :'akun', '${o}', :'harga', :'margin', 'percent', 1000, ${String(rekanan)}, ${String(margin)}, ${String(rekanan + margin)}, 0,
                  '${t.id}', '${t.kode}', ${String(biaya)}, ${mdr === null ? "NULL" : String(mdr)}, ${String(rekanan - (mdr ?? 0))}, ${String(rekanan + margin + biaya)});
        INSERT INTO app.payment_attempt (id, created_by, patient_order_id, order_price_lock_id, idempotency_key, gateway_provider,
            gateway_order_ref, payment_method_code, amount_idr, due_minutes, expires_at)
          VALUES ('${percobaan}', :'akun', '${o}', '${lock}', '${uuidv7()}', 'doku_simulation',
                  'PP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-${kode(6)}',
                  '${t.kode}', ${String(rekanan + margin + biaya)}, 60, now() + interval '1 hour');`,
    };
  };
  const awal = (o: string, nomor: string, jenis: string) => `
    INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id)
      VALUES ('${o}', :'akun', '${nomor}', '${jenis}', :'pasien', :'penerima', :'klinik', '${uuidv7()}');
    INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
      VALUES ('${uuidv7()}', '${o}', '${jenis}', 1, NULL, 'awaiting_payment', 'patient', :'akun', '${uuidv7()}');
    INSERT INTO app.order_state (patient_order_id, status, version) VALUES ('${o}', 'awaiting_payment', 1);`;
  for (const p of pesanan) {
    const o = uuidv7();
    perintah += awal(o, p.nomor, p.jenis);
    if (p.percobaanAwal !== undefined) {
      perintah += kunci(o, true, p.percobaanAwal - 10000, 10000, 0, 1).sql;
    }
    const k = kunci(o, p.mdr !== null, p.rekanan, p.margin, p.biaya, p.mdr);
    const penerimaan = uuidv7();
    perintah += `${k.sql}
      INSERT INTO app.payment_receipt (id, payment_attempt_id, patient_order_id, amount_received_idr, received_at, outcome)
        VALUES ('${penerimaan}', '${k.percobaan}', '${o}', ${String(k.total)}, now(), 'captured');
      INSERT INTO app.payment_capture (id, patient_order_id, payment_receipt_id, payment_attempt_id, amount_idr)
        VALUES ('${uuidv7()}', '${o}', '${penerimaan}', '${k.percobaan}', ${String(k.total)});
      INSERT INTO app.order_status_event (id, created_at, patient_order_id, order_kind, version, from_status, to_status, reason_code, actor_type, correlation_id)
        VALUES ('${uuidv7()}', now() - interval '${String(p.menitLalu)} minutes', '${o}', '${p.jenis}', 2, 'awaiting_payment', 'confirmed', 'payment_captured', 'system', '${uuidv7()}');
      UPDATE app.order_state SET status = 'confirmed', version = 2, updated_at = now() WHERE patient_order_id = '${o}';`;
    if (p.akhir !== "confirmed") {
      perintah += `
        INSERT INTO app.order_status_event (id, created_at, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
          VALUES ('${uuidv7()}', now() - interval '${String(p.menitLalu - 5)} minutes', '${o}', '${p.jenis}', 3, 'confirmed', '${p.akhir}', 'patient', :'akun', '${uuidv7()}');
        UPDATE app.order_state SET status = '${p.akhir}', version = 3, updated_at = now() WHERE patient_order_id = '${o}';`;
    }
  }
  // Pesanan kedaluwarsa tanpa pembayaran: tidak termasuk laporan.
  const d = uuidv7();
  perintah += awal(d, NOMOR.d, "clinic_registration");
  perintah += kunci(d, true, 100000, 10000, 0, 700).sql;
  perintah += `
    INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, correlation_id)
      VALUES ('${uuidv7()}', '${d}', 'clinic_registration', 2, 'awaiting_payment', 'expired', 'system', '${uuidv7()}');
    UPDATE app.order_state SET status = 'expired', version = 2, updated_at = now() WHERE patient_order_id = '${d}';`;
  sql(E2E.dbSuperuser(), perintah, v);
}

/** Tanggal `YYYY-MM-DD` menurut WIB, `hariLalu` hari sebelum sekarang. */
function tanggalWib(hariLalu: number): string {
  return new Date(Date.now() + 7 * 3_600_000 - hariLalu * 86_400_000).toISOString().slice(0, 10);
}

async function bukaLaporan(p: Page): Promise<void> {
  await p.goto(`${E2E.backoffice()}/aplikasi/umum`);
  const nav = p.getByRole("navigation", { name: "Menu" });
  const tautan = nav.locator('a[href="/laporan-transaksi"]');
  await expect(tautan).toHaveCount(1);
  if (!(await tautan.isVisible())) await nav.getByRole("button", { name: /^Lainnya/ }).click();
  await expect(tautan).toBeVisible();
  await tautan.click();
  await expect(p.getByRole("heading", { level: 1, name: "Laporan transaksi pasien" })).toBeVisible();
}

/** Periode dua hari terakhir (WIB) dan, bila ada, rekanan uji; lalu Terapkan. */
async function terapkanPeriode(p: Page, rekanan: boolean): Promise<void> {
  await p.getByLabel("Dari tanggal", { exact: true }).fill(tanggalWib(2));
  await p.getByLabel("Sampai tanggal", { exact: true }).fill(tanggalWib(0));
  if (rekanan) await p.getByLabel("Rekanan", { exact: true }).selectOption({ label: KLINIK });
  await p.getByRole("button", { name: "Terapkan" }).click();
}

const NAMA_TABEL = "Transaksi pasien yang sudah dibayar, terbaru di atas";

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  seed();
  const [f, s, v] = [
    await buatAdmin("keuangan-laporan", ["finance"]),
    await buatAdmin("super-laporan", ["super_admin"]),
    await buatAdmin("verifikator-laporan", ["verifier"]),
  ];
  idKeuangan = f.accountId;
  keuangan = await konteksBaru(browser);
  await masuk(keuangan, E2E.backoffice(), f.akun);
  superAdmin = await konteksBaru(browser);
  await masuk(superAdmin, E2E.backoffice(), s.akun);
  verifikator = await konteksBaru(browser);
  await masuk(verifikator, E2E.backoffice(), v.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("LT-1: menu Laporan transaksi untuk Keuangan; tiga transaksi terbaru dulu dengan harga terkunci yang dibayar, ringkasan seluruh hasil", async () => {
  await bukaLaporan(keuangan);
  await terapkanPeriode(keuangan, true);
  const tabel = keuangan.getByRole("table", { name: NAMA_TABEL });
  await expect(tabel).toBeVisible();
  const baris = tabel.getByRole("row").filter({ hasText: KLINIK });
  await expect(baris).toHaveCount(3);
  // Terbaru dulu: A (10 menit), B (20), C (30).
  await expect(baris.nth(0)).toContainText(NOMOR.a);
  await expect(baris.nth(0)).toContainText("Pendaftaran klinik");
  await expect(baris.nth(0)).toContainText("Status: Terkonfirmasi");
  await expect(baris.nth(0)).toContainText("QRIS");
  await expect(baris.nth(0)).toContainText("MDR QRIS, dari bagian rekanan");
  await expect(baris.nth(0)).toContainText("Rp700");
  await expect(baris.nth(0)).toContainText("Rp99.300");
  await expect(baris.nth(0)).toContainText("Rp110.000");
  await expect(baris.nth(1)).toContainText(NOMOR.b);
  await expect(baris.nth(1)).toContainText("Pendaftaran lab");
  await expect(baris.nth(1)).toContainText("Status: Dibatalkan pasien");
  await expect(baris.nth(1)).toContainText("Virtual account BCA");
  await expect(baris.nth(1)).toContainText("Biaya transaksi, dari pasien");
  await expect(baris.nth(1)).toContainText("Rp4.440");
  await expect(baris.nth(1)).toContainText("Rp224.440");
  // C memakai harga terkunci percobaan yang dibayar (Rp110.000), bukan percobaan pertama (Rp99.000).
  await expect(baris.nth(2)).toContainText(NOMOR.c);
  await expect(baris.nth(2)).toContainText("Rp110.000");
  await expect(baris.nth(2)).not.toContainText("Rp99.000");
  // Pesanan kedaluwarsa tanpa pembayaran dan data pasien tidak tampil.
  await expect(keuangan.getByText(NOMOR.d)).toHaveCount(0);
  await expect(keuangan.getByText("Pasien Sintetis Laporan")).toHaveCount(0);
  // Ringkasan seluruh hasil saringan.
  const ringkasan = keuangan.getByRole("region", { name: "Ringkasan hasil saringan" });
  await expect(ringkasan).toContainText("Transaksi");
  await expect(ringkasan).toContainText("3");
  await expect(ringkasan).toContainText("Rp444.440");
  await expect(ringkasan).toContainText("Rp40.000");
  await expect(ringkasan).toContainText("Rp398.600");
  await expect(ringkasan).toContainText("Harga rekanan Rp400.000");
  await expect(ringkasan).toContainText("Biaya transaksi pasien Rp4.440");
  await expect(ringkasan).toContainText("MDR QRIS Rp1.400");
  await expect(keuangan.getByText("Belum tersedia di laporan ini")).toBeVisible();
  await expect(keuangan.getByText("Mode simulasi")).toBeVisible();
  await cuplik(keuangan, "laporan-transaksi-01-laporan");
});

test("LT-2: saringan jenis layanan menghitung ulang ringkasan; periode terbalik ditolak di layar", async () => {
  await keuangan.getByLabel("Jenis layanan", { exact: true }).selectOption({ label: "Pendaftaran lab" });
  await keuangan.getByRole("button", { name: "Terapkan" }).click();
  const tabel = keuangan.getByRole("table", { name: NAMA_TABEL });
  await expect(tabel.getByRole("row").filter({ hasText: KLINIK })).toHaveCount(1);
  await expect(tabel).toContainText(NOMOR.b);
  await expect(tabel).not.toContainText(NOMOR.a);
  const ringkasan = keuangan.getByRole("region", { name: "Ringkasan hasil saringan" });
  await expect(ringkasan).toContainText("Rp224.440");
  await expect(ringkasan).not.toContainText("Rp444.440");
  await cuplik(keuangan, "laporan-transaksi-02-saringan");
  // Periode terbalik: pesan di isian, tanpa permintaan baru (tabel tetap).
  await keuangan.getByLabel("Dari tanggal", { exact: true }).fill(tanggalWib(0));
  await keuangan.getByLabel("Sampai tanggal", { exact: true }).fill(tanggalWib(3));
  await keuangan.getByRole("button", { name: "Terapkan" }).click();
  await expect(keuangan.getByText("Tanggal akhir tidak boleh sebelum tanggal awal.")).toBeVisible();
  await expect(tabel).toContainText(NOMOR.b);
  // Atur ulang kembali ke bulan berjalan tanpa jenis.
  await keuangan.getByRole("button", { name: "Atur ulang" }).click();
  await expect(keuangan.getByLabel("Jenis layanan", { exact: true })).toHaveValue("");
  await expect(keuangan.getByText("Tanggal akhir tidak boleh sebelum tanggal awal.")).toHaveCount(0);
});

test("LT-3: Keuangan mengekspor CSV sesuai saringan; unduhan tercatat E-12 tanpa isi baris", async () => {
  await terapkanPeriode(keuangan, true);
  await expect(keuangan.getByRole("table", { name: NAMA_TABEL }).getByRole("row").filter({ hasText: KLINIK })).toHaveCount(3);
  const [unduhan] = await Promise.all([keuangan.waitForEvent("download"), keuangan.getByRole("button", { name: "Ekspor CSV" }).click()]);
  expect(unduhan.suggestedFilename()).toMatch(/^transaksi-pasien-\d{8}T\d{6}Z\.csv$/);
  const dir = await mkdtemp(join(tmpdir(), "lt-"));
  const jalur = join(dir, "transaksi.csv");
  await unduhan.saveAs(jalur);
  const isi = (await readFile(jalur)).toString("utf8");
  await rm(dir, { recursive: true, force: true });
  expect(isi.startsWith("﻿")).toBe(true);
  const baris = isi.trim().split("\r\n");
  expect(baris).toHaveLength(4);
  expect(baris[0]).toContain('"nomor_pesanan"');
  for (const n of [NOMOR.a, NOMOR.b, NOMOR.c]) expect(isi).toContain(`"${n}"`);
  expect(isi).not.toContain(NOMOR.d);
  expect(isi).not.toContain("Pasien Sintetis Laporan");
  await expect(keuangan.getByText("diunduh (3 transaksi). Unduhan ini tercatat di audit log.")).toBeVisible();
  // Event E-12 sampai di database audit lewat relay (asinkron): tunggu, lalu periksa isinya. Satu pernyataan: milik akun
  // ini, memuat jumlah baris, dan tidak memuat nomor pesanan.
  await expect
    .poll(
      () =>
        sql(
          E2E.dbAudit(),
          `SELECT count(*) FROM audit.audit_event e WHERE e.action_name = 'patient_transactions_exported' AND e.event_code = 'e_12'
             AND (to_jsonb(e))::text LIKE '%' || :'akun' || '%' AND (to_jsonb(e))::text LIKE '%row_count%'
             AND (to_jsonb(e))::text NOT LIKE '%' || :'a' || '%' AND (to_jsonb(e))::text NOT LIKE '%' || :'b' || '%' AND (to_jsonb(e))::text NOT LIKE '%' || :'c' || '%'`,
          { akun: idKeuangan, a: NOMOR.a, b: NOMOR.b, c: NOMOR.c },
        ),
      { timeout: 60_000 },
    )
    .toBe("1");
});

test("LT-5 (TD-1626): pola tabel ringkas; di 390 px tanpa gulir samping, Pesanan dan Total terlihat, rincian berlabel di bawah nomor; di 1440 delapan kolom", async () => {
  await keuangan.setViewportSize({ width: 1440, height: 900 });
  await bukaLaporan(keuangan);
  await terapkanPeriode(keuangan, true);
  const tabel = keuangan.getByRole("table", { name: NAMA_TABEL });
  const baris = tabel.getByRole("row").filter({ hasText: KLINIK });
  await expect(baris).toHaveCount(3);
  const sekunder = ["Waktu bayar", "Metode", "Harga rekanan", "Margin", "Biaya metode", "Bagian rekanan"];
  for (const h of [...sekunder, "Pesanan", "Total dibayar"]) await expect(tabel.getByRole("columnheader", { name: h, exact: true })).toBeVisible();
  await expect(tabel.locator(".rs-ringkas-ponsel").first()).toBeHidden();

  await keuangan.setViewportSize({ width: 390, height: 844 });
  await expect(tabel.locator(".rs-ringkas-ponsel").first()).toBeVisible();
  expect(await keuangan.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  const gulir = await keuangan.locator(".bo-tabel-bungkus").first().evaluate((el) => el.scrollWidth - el.clientWidth);
  expect(gulir, `bungkus tabel bergulir ${String(gulir)} px`).toBeLessThanOrEqual(0);
  for (const h of sekunder) await expect(tabel.getByRole("columnheader", { name: h, exact: true })).toBeHidden();
  for (const h of ["Pesanan", "Total dibayar"]) await expect(tabel.getByRole("columnheader", { name: h, exact: true })).toBeVisible();
  // Baris A (QRIS): total dan rincian berlabel terlihat di dalam layar; MDR berlabel, bukan biaya transaksi.
  const a = baris.nth(0);
  const total = a.locator(".bo-sel-total");
  await expect(total).toBeVisible();
  await expect(total).toHaveText("Rp110.000");
  const kotak = await total.boundingBox();
  expect((kotak?.x ?? 0) + (kotak?.width ?? 999)).toBeLessThanOrEqual(390.5);
  const ringkas = a.locator(".rs-ringkas-ponsel");
  await expect(ringkas.locator("dt")).toHaveText(["Dibayar", "Metode", "Harga rekanan", "Margin", "MDR QRIS", "Bagian rekanan"]);
  await expect(ringkas).toContainText("Rp99.300");
  await expect(ringkas).toContainText("SIMULASI");
  // Baris B (virtual account): biaya transaksi dibayar pasien.
  await expect(baris.nth(1).locator(".rs-ringkas-ponsel dt")).toContainText(["Biaya transaksi pasien"]);
  await expect(baris.nth(1).locator(".rs-ringkas-ponsel")).toContainText("Rp4.440");
  await cuplik(keuangan, "laporan-transaksi-03-tabel-ringkas");
  await keuangan.setViewportSize({ width: 1440, height: 900 });
});

test("LT-4: Super Admin membaca tetapi ekspor ditolak; Verifikator tidak melihat menu dan API menolak 403", async () => {
  await bukaLaporan(superAdmin);
  await terapkanPeriode(superAdmin, false);
  await expect(superAdmin.getByRole("table", { name: NAMA_TABEL })).toBeVisible();
  await expect(superAdmin.getByRole("region", { name: "Ringkasan hasil saringan" })).toContainText("Transaksi");
  await superAdmin.getByRole("button", { name: "Ekspor CSV" }).click();
  await expect(superAdmin.getByText("Ekspor gagal")).toBeVisible();
  await expect(superAdmin.getByText(/Ekspor hanya untuk sub-peran Keuangan/)).toBeVisible();
  const e = await bff(superAdmin, "GET", "/backoffice/v1/patient-transactions/export");
  expect(e.status).toBe(403);
  expect(rc(e.teks)).toBe(RC.tidakDiizinkan);

  await verifikator.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await expect(verifikator.getByRole("navigation", { name: "Menu" }).locator('a[href="/laporan-transaksi"]')).toHaveCount(0);
  for (const jalur of ["", "/summary", "/export"]) {
    const r = await bff(verifikator, "GET", `/backoffice/v1/patient-transactions${jalur}`);
    expect(r.status).toBe(403);
    expect(rc(r.teks)).toBe(RC.tidakDiizinkan);
  }
  await verifikator.goto(`${E2E.backoffice()}/laporan-transaksi`);
  await expect(verifikator.getByText(/hanya untuk sub-peran Keuangan dan Super Admin/).first()).toBeVisible();
});
