// US-1405 AC1-AC3 (TC-US-1405-1..4): pemantauan dan status integrasi per rekanan di Back Office (Portal Rekanan). Pekerja
// proses `worker` sungguhan menjadikan rekanan Aktif yang gagal terus lebih dari 30 menit Terganggu (E-10 pelaku sistem);
// Beranda Portal Rekanan menampilkan kartu "Integrasi terganggu" dan angka di tab; tabel pemantauan menandai Terganggu di
// atas tabel; Super Admin mengubah status Uji → Aktif dengan alasan (E-10 tanpa teks alasan); status basi 409 3005,
// Terganggu dipilih 422, Konten dan Petugas PDP 403, semuanya tanpa perubahan.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-integrasi-rekanan.spec.ts` (stack sekali pakai), bukan
// oleh vitest atau scripts/verify.sh. Mode serial. Cuplikan desktop 1440 dan ponsel 390 hanya bila E2E_CUPLIKAN diisi.

import { randomBytes } from "node:crypto";
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { jeda, masuk } from "./lib/alur.ts";
import { bff, rc } from "./lib/bff.ts";
import { buatAdmin, sql, uuidv7 } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";

test.describe.configure({ mode: "serial" });

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

const konteks: BrowserContext[] = [];
let verifikator: Page;
let superAdmin: Page;
let konten: Page;
let pdp: Page;
let terganggu = "";
let namaTerganggu = "";
let uji = "";
let namaUji = "";
let sehat = "";

async function konteksBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

async function foto(p: Page, nama: string): Promise<void> {
  const dir = process.env["E2E_CUPLIKAN"];
  if (dir === undefined || dir === "") return;
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' }).catch(() => undefined);
  await p.evaluate(() => document.fonts.ready);
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await jeda(500);
    await p.screenshot({ path: `${dir}/${nama}-${l.label}.png`, fullPage: true });
  }
  await p.setViewportSize({ width: 1440, height: 900 });
}

/** Rekanan Aktif sintetis (superuser, pola lib/katalog.ts). */
function buatRekanan(jenis: "clinic" | "lab", nama: string, integrasi: "active" | "testing", sumber: "own_system" | "rme_minimal"): string {
  const id = uuidv7();
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name,
                              time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at)
       VALUES (:'id', :'legal', :'nama', :'jenis', 'Jl. Uji Sintetis No. 5', 'Sulawesi Selatan', 'Makassar',
               'Asia/Makassar', :'sumber', 'active', :'integrasi', now() - interval '2 days');`,
    { id, legal: `PT ${nama}`, nama, jenis, integrasi, sumber },
  );
  return id;
}

const statusIntegrasi = (p: string): string =>
  sql(E2E.dbSuperuser(), "SELECT integration_status || '|' || coalesce(integration_status_reason, '-') FROM app.partner WHERE id = :'p'", { p });

async function tungguOutboxKosong(): Promise<void> {
  let sisa = "";
  for (let i = 0; i < 30; i += 1) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa === "0") break;
    await jeda(1_000);
  }
  expect(sisa).toBe("0");
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  const hex = randomBytes(3).toString("hex").toUpperCase();
  namaTerganggu = `Klinik Pantau Gangguan ${hex}`;
  namaUji = `Lab Pantau Uji ${hex}`;
  terganggu = buatRekanan("clinic", namaTerganggu, "active", "own_system");
  uji = buatRekanan("lab", namaUji, "testing", "rme_minimal");
  sehat = buatRekanan("clinic", `Klinik Pantau Sehat ${hex}`, "active", "rme_minimal");
  // Rentetan gagal 31 menit tanpa satu pun sinkron berhasil (T-32), dengan tiga galat masuk tercatat; rekanan sehat
  // berhasil sinkron 5 menit lalu.
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.integration_error_log (id, created_at, partner_id, direction, message_type, error_code, http_status, correlation_id)
       SELECT gen_random_uuid(), now() - (g * interval '10 minutes'), :'p', 'inbound', 'slot_changes', :'kode', 422, gen_random_uuid()
         FROM generate_series(1, 3) AS g;
     INSERT INTO app.partner_integration_health (id, created_at, updated_at, partner_id, last_success_at, last_failure_at, failing_since)
       VALUES (gen_random_uuid(), now(), now(), :'p', now() - interval '3 hours', now() - interval '10 minutes', now() - interval '31 minutes'),
              (gen_random_uuid(), now(), now(), :'s', now() - interval '5 minutes', NULL, NULL);`,
    { p: terganggu, s: sehat, kode: RC.dataTidakValid },
  );
  const [v, sa, k, d] = [
    await buatAdmin("verifikator-integrasi", ["verifier"]),
    await buatAdmin("super-integrasi", ["super_admin"]),
    await buatAdmin("konten-integrasi", ["content"]),
    await buatAdmin("pdp-integrasi", ["privacy_officer"]),
  ];
  verifikator = await konteksBaru(browser);
  await masuk(verifikator, E2E.backoffice(), v.akun);
  superAdmin = await konteksBaru(browser);
  await masuk(superAdmin, E2E.backoffice(), sa.akun);
  konten = await konteksBaru(browser);
  await masuk(konten, E2E.backoffice(), k.akun);
  pdp = await konteksBaru(browser);
  await masuk(pdp, E2E.backoffice(), d.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("IR-1 (AC2, TC-US-1405-2): pekerja menjadikan Aktif yang gagal terus 31 menit Terganggu; E-10 pelaku sistem; Beranda dan tab memberi peringatan", async () => {
  test.setTimeout(180_000);
  let status = "";
  for (let i = 0; i < 90; i += 1) {
    status = statusIntegrasi(terganggu);
    if (status.startsWith("disrupted")) break;
    await jeda(1_000);
  }
  expect(status).toBe("disrupted|-");
  expect(statusIntegrasi(sehat)).toBe("active|-");
  expect(statusIntegrasi(uji)).toBe("testing|-");
  await tungguOutboxKosong();
  expect(
    sql(E2E.dbAudit(), "SELECT string_agg(event_code || ':' || action_name || ':' || actor_type || ':' || (after_values ->> 'integration_status'), ',') FROM audit.audit_event WHERE object_type = 'partner' AND object_id = :'p'", {
      p: terganggu,
    }),
  ).toBe("e_10:partner_integration_disrupted:system:disrupted");

  const jumlah = sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.partner WHERE deleted_at IS NULL AND integration_status = 'disrupted'");
  await verifikator.goto(`${E2E.backoffice()}/aplikasi/rekanan`);
  const kartu = verifikator.getByRole("region", { name: "Integrasi terganggu" });
  await expect(kartu.locator(".bo-q__besar")).toHaveText(`${jumlah}rekanan`);
  await expect(kartu).toContainText("tidak tampil untuk pasien");
  await expect(verifikator.getByRole("link", { name: `Pemantauan integrasi, ${jumlah} menunggu` })).toBeVisible();
  await foto(verifikator, "01-beranda-rekanan-integrasi-terganggu");
});

test("IR-2 (AC1, AC3, TC-US-1405-1): tabel status, sinkron terakhir berhasil, galat 24 jam; Terganggu diperingatkan di atas tabel; saring status", async () => {
  await verifikator.getByRole("region", { name: "Integrasi terganggu" }).getByRole("link", { name: /Buka antrean/ }).click();
  await verifikator.waitForURL(/\/integrasi-rekanan$/);
  const peringatan = verifikator.getByText(/rekanan berstatus Terganggu/);
  await expect(peringatan).toBeVisible();
  await expect(verifikator.getByRole("status").filter({ hasText: namaTerganggu })).toBeVisible();
  const tabel = verifikator.getByRole("table", { name: "Pemantauan integrasi rekanan" });
  const baris = tabel.getByRole("row").filter({ hasText: namaTerganggu });
  await expect(baris).toContainText("Terganggu");
  await expect(baris).toContainText("Gagal terus");
  await expect(baris.locator("td").nth(2)).toHaveText("3");
  await expect(tabel.getByRole("row").filter({ hasText: namaUji })).toContainText("Uji coba");
  await expect(tabel.getByRole("row").filter({ hasText: namaUji })).toContainText("Belum pernah");
  const kpi = sql(
    E2E.dbSuperuser(),
    "SELECT count(*) FILTER (WHERE partner_type = 'clinic') || '|' || count(*) FILTER (WHERE partner_type = 'lab') FROM app.partner WHERE deleted_at IS NULL AND lifecycle_status = 'active' AND integration_status = 'active'",
  );
  const [klinik, lab] = kpi.split("|");
  await expect(verifikator.getByText("Klinik terintegrasi").locator("..")).toContainText(klinik ?? "");
  await expect(verifikator.getByText("Lab terintegrasi").locator("..")).toContainText(lab ?? "");
  await foto(verifikator, "02-pemantauan-integrasi");
  await verifikator.getByLabel("Status integrasi").selectOption("disrupted");
  await expect(tabel.getByRole("row").filter({ hasText: namaUji })).toHaveCount(0);
  await expect(tabel.getByRole("row").filter({ hasText: namaTerganggu })).toHaveCount(1);
});

test("IR-3 (AC1, US-1401 AC2): Super Admin mengubah Uji → Aktif dengan alasan; Terganggu tidak dapat dipilih; E-10 tanpa teks alasan", async () => {
  await superAdmin.goto(`${E2E.backoffice()}/integrasi-rekanan/${uji}`);
  await expect(superAdmin.getByRole("heading", { name: namaUji, level: 1 })).toBeVisible();
  const grup = superAdmin.getByRole("group", { name: "Status baru" });
  await expect(grup.getByRole("radio")).toHaveCount(2);
  await expect(grup.getByRole("radio", { name: "Terganggu" })).toHaveCount(0);
  await superAdmin.getByRole("button", { name: "Simpan status" }).click();
  await expect(superAdmin.getByText("Pilih status baru.")).toBeVisible();
  await expect(superAdmin.getByText("Tulis alasan perubahan status.")).toBeVisible();
  expect(statusIntegrasi(uji)).toBe("testing|-");
  await grup.getByRole("radio", { name: "Aktif", exact: true }).check();
  await superAdmin.getByLabel("Alasan (wajib)").fill("Semua skenario wajib lulus di lingkungan uji");
  await foto(superAdmin, "03-detail-ubah-status");
  await superAdmin.getByRole("button", { name: "Simpan status" }).click();
  await expect(superAdmin.getByText("Status integrasi menjadi Aktif.")).toBeVisible();
  await expect(superAdmin.getByText("Semua skenario wajib lulus di lingkungan uji")).toBeVisible();
  expect(statusIntegrasi(uji)).toBe("active|Semua skenario wajib lulus di lingkungan uji");
  await foto(superAdmin, "04-detail-tersimpan");
  await tungguOutboxKosong();
  const ev = sql(
    E2E.dbAudit(),
    "SELECT string_agg(action_name || ':' || actor_type || ':' || (before_values ->> 'integration_status') || '>' || (after_values ->> 'integration_status') || ':' || array_to_string(changed_fields, '+'), ',') FROM audit.audit_event WHERE object_type = 'partner' AND object_id = :'p' AND event_code = 'e_10'",
    { p: uji },
  );
  expect(ev).toBe("partner_integration_status_changed:account:testing>active:integration_status+integration_status_reason");
  expect(sql(E2E.dbAudit(), "SELECT count(*) FROM audit.audit_event WHERE object_id = :'p' AND (after_values::text LIKE '%skenario%' OR before_values::text LIKE '%skenario%')", { p: uji })).toBe("0");
});

test("IR-4 (TC-US-1405-4, AC1 negatif): status basi 409 3005, Terganggu 422, Konten dan Petugas PDP 403; tanpa perubahan", async () => {
  const basi = await bff(superAdmin, "PUT", `/backoffice/v1/partner-integrations/${uji}/status`, { status: "inactive", expected_status: "testing", reason: "Basi" });
  expect(basi.status).toBe(409);
  expect(rc(basi.teks)).toBe(RC.konflikStatus);
  const sistem = await bff(superAdmin, "PUT", `/backoffice/v1/partner-integrations/${uji}/status`, { status: "disrupted", expected_status: "active", reason: "Coba" });
  expect(sistem.status).toBe(422);
  expect(rc(sistem.teks)).toBe(RC.dataTidakValid);
  for (const p of [konten, pdp]) {
    // CR-063 (TD-1043): menu Pemantauan integrasi milik Portal Rekanan.
    await p.goto(`${E2E.backoffice()}/aplikasi/rekanan`);
    for (const r of [
      await bff(p, "GET", "/backoffice/v1/partner-integrations"),
      await bff(p, "GET", `/backoffice/v1/partner-integrations/${uji}`),
      await bff(p, "PUT", `/backoffice/v1/partner-integrations/${uji}/status`, { status: "inactive", expected_status: "active", reason: "Coba" }),
    ]) {
      expect(r.status).toBe(403);
      expect(rc(r.teks)).toBe(RC.tidakDiizinkan);
    }
    await expect(p.getByRole("link", { name: /Pemantauan integrasi/ })).toHaveCount(0);
  }
  expect(statusIntegrasi(uji)).toBe("active|Semua skenario wajib lulus di lingkungan uji");
  await tungguOutboxKosong();
  expect(sql(E2E.dbAudit(), "SELECT count(*) FROM audit.audit_event WHERE object_id = :'p' AND event_code = 'e_10'", { p: uji })).toBe("1");
});

test("IR-5: detail rekanan Terganggu: peringatan berarahan, galat terbaru tanpa isi pesan, tampilan ponsel", async () => {
  await verifikator.goto(`${E2E.backoffice()}/integrasi-rekanan/${terganggu}`);
  await expect(verifikator.getByText("Integrasi terganggu", { exact: true })).toBeVisible();
  const galat = verifikator.getByRole("table", { name: "Galat integrasi terbaru" });
  await expect(galat.getByRole("row")).toHaveCount(4);
  await expect(galat).toContainText("Masuk dari rekanan");
  await expect(galat).toContainText("Perubahan slot");
  await expect(verifikator.getByRole("group", { name: "Status baru" }).getByRole("radio")).toHaveCount(3);
  // Ponsel 390 px: halaman detail tidak melebar ke samping (tabel galat bergulir di dalam kartunya sendiri).
  await verifikator.setViewportSize({ width: 390, height: 844 });
  await expect.poll(() => verifikator.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  await verifikator.setViewportSize({ width: 1440, height: 900 });
  await foto(verifikator, "05-detail-terganggu");
});
