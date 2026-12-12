// US-810 AC1: Keuangan mengatur biaya rekanan klinik atau lab (tidak ada, langganan per bulan, per pendaftaran) di halaman
// Keuangan rekanan. Lab tanpa pengaturan diberi tahu "belum diatur"; langganan berlaku segera, per pendaftaran dijadwalkan;
// riwayat tetap ada; E-14 tercatat dengan nilai lama dan baru; Verifikator hanya membaca; Layanan Pelanggan ditolak 403
// oleh API; outlet (apotek) tidak punya bagian biaya rekanan dan API menolak 422 tanpa baris baru.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-biaya-rekanan.spec.ts` (stack sekali pakai), bukan oleh
// vitest atau scripts/verify.sh. Mode serial. Cuplikan desktop 1440 dan ponsel 390 hanya bila E2E_CUPLIKAN_US810 diisi.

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
let keuangan: Page;
let verifikator: Page;
let layanan: Page;
let lab = "";
let apotek = "";

async function konteksBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

async function foto(p: Page, nama: string): Promise<void> {
  const dir = process.env["E2E_CUPLIKAN_US810"];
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

/** Rekanan Aktif sintetis berjenis `jenis` (data uji langsung lewat superuser, pola lib/katalog.ts). */
function buatRekanan(jenis: "lab" | "pharmacy", nama: string): string {
  const id = uuidv7();
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name,
                              time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at)
       VALUES (:'id', :'legal', :'nama', :'jenis', 'Jl. Uji Sintetis No. 3', 'DKI Jakarta', 'Jakarta Timur',
               'Asia/Jakarta', 'own_system', 'active', 'active', now());`,
    { id, legal: `PT ${nama}`, nama, jenis },
  );
  return id;
}

const jumlahBiaya = (p: string): string =>
  sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.partner_fee_rule WHERE partner_id = :'p'", { p });

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  const hex = randomBytes(3).toString("hex");
  lab = buatRekanan("lab", `Lab Biaya ${hex}`);
  apotek = buatRekanan("pharmacy", `Apotek Biaya ${hex}`);
  const [f, v, cs] = [
    await buatAdmin("keuangan-biaya", ["finance"]),
    await buatAdmin("verifikator-biaya", ["verifier"]),
    await buatAdmin("layanan-biaya", ["customer_service"]),
  ];
  keuangan = await konteksBaru(browser);
  await masuk(keuangan, E2E.backoffice(), f.akun);
  verifikator = await konteksBaru(browser);
  await masuk(verifikator, E2E.backoffice(), v.akun);
  layanan = await konteksBaru(browser);
  await masuk(layanan, E2E.backoffice(), cs.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("BR-1: lab tanpa pengaturan diberi tahu belum diatur; Keuangan mengatur langganan Rp500.000 per bulan segera", async () => {
  await keuangan.goto(`${E2E.backoffice()}/rekanan-keuangan/${lab}`);
  const bagian = keuangan.locator("section[aria-labelledby='judul-biaya-rekanan']");
  await expect(bagian.getByText("Belum ada biaya rekanan yang berlaku")).toBeVisible();
  await foto(keuangan, "40-biaya-rekanan-belum-diatur");
  const form = keuangan.getByRole("form", { name: "Atur biaya rekanan" });
  await form.getByRole("button", { name: "Simpan biaya rekanan" }).click();
  await expect(form.getByText(/Isi nominal Rupiah tanpa desimal/)).toBeVisible();
  expect(jumlahBiaya(lab)).toBe("0");
  await form.getByLabel("Nominal per bulan (Rp)").fill("500.000");
  await form.getByRole("button", { name: "Simpan biaya rekanan" }).click();
  await expect(keuangan.getByText("Biaya rekanan baru berlaku sekarang.")).toBeVisible();
  await expect(bagian.getByText("Rp500.000 per bulan")).toBeVisible();
  await expect(bagian.getByText("Belum ada biaya rekanan yang berlaku")).toHaveCount(0);
});

test("BR-2: per pendaftaran dijadwalkan; riwayat mendatang dan berlaku; E-14 nilai lama dan baru", async () => {
  const form = keuangan.getByRole("form", { name: "Atur biaya rekanan" });
  await form.getByLabel("Jenis biaya rekanan").selectOption("per_registration");
  await form.getByLabel("Nominal per pendaftaran (Rp)").fill("25000");
  await form.getByLabel("Berlaku mulai (opsional)").fill("2090-01-01T08:00");
  await form.getByRole("button", { name: "Simpan biaya rekanan" }).click();
  await expect(keuangan.getByText("Biaya rekanan baru tersimpan dan berlaku pada waktu yang dipilih.")).toBeVisible();
  const bagian = keuangan.locator("section[aria-labelledby='judul-biaya-rekanan']");
  await expect(bagian.getByText("Rp25.000 per pendaftaran")).toBeVisible();
  await expect(bagian.getByText("Mendatang")).toBeVisible();
  await expect(bagian.getByText("Berlaku sekarang")).toBeVisible();
  await foto(keuangan, "41-biaya-rekanan-riwayat");
  expect(jumlahBiaya(lab)).toBe("2");
  expect(
    sql(E2E.dbSuperuser(), "SELECT string_agg(fee_type || ':' || coalesce(amount_idr::text, '-'), ',' ORDER BY effective_from) FROM app.partner_fee_rule WHERE partner_id = :'p'", {
      p: lab,
    }),
  ).toBe("monthly_subscription:500000,per_registration:25000");

  let sisa = "";
  for (let i = 0; i < 30; i += 1) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa === "0") break;
    await jeda(1_000);
  }
  expect(sisa).toBe("0");
  const ev = sql(
    E2E.dbAudit(),
    "SELECT string_agg(coalesce(after_values ->> 'fee_type', '') || ':' || coalesce(before_values ->> 'fee_type', '-'), ',' ORDER BY occurred_at) FROM audit.audit_event WHERE event_code = 'e_14' AND action_name = 'partner_fee_rule_set' AND tenant_id = :'p'",
    { p: lab },
  );
  // Biaya berlaku sebelum baris kedua adalah langganan (baris mendatang tidak menggantikannya sebelum berlaku).
  expect(ev).toBe("monthly_subscription:-,per_registration:monthly_subscription");
});

test("BR-3: Verifikator hanya membaca; Layanan Pelanggan 403; apotek tanpa bagian biaya rekanan dan API 422, tanpa baris baru", async () => {
  await verifikator.goto(`${E2E.backoffice()}/rekanan-keuangan/${lab}`);
  await expect(verifikator.locator("section[aria-labelledby='judul-biaya-rekanan']").getByText("Rp500.000 per bulan")).toBeVisible();
  await expect(verifikator.getByRole("form", { name: "Atur biaya rekanan" })).toHaveCount(0);
  for (const p of [verifikator, layanan]) {
    if (p === layanan) await layanan.goto(E2E.backoffice());
    const r = await bff(p, "POST", `/backoffice/v1/partners/${lab}/partner-fee-rules`, { fee_type: "none" });
    expect(r.status).toBe(403);
    expect(rc(r.teks)).toBe(RC.tidakDiizinkan);
  }
  expect(jumlahBiaya(lab)).toBe("2");

  await keuangan.goto(`${E2E.backoffice()}/rekanan-keuangan/${apotek}`);
  await expect(keuangan.locator("section[aria-labelledby='judul-margin']")).toBeVisible();
  await expect(keuangan.locator("section[aria-labelledby='judul-biaya-rekanan']")).toHaveCount(0);
  await expect(keuangan.getByRole("form", { name: "Atur biaya rekanan" })).toHaveCount(0);
  const r = await bff(keuangan, "POST", `/backoffice/v1/partners/${apotek}/partner-fee-rules`, {
    fee_type: "monthly_subscription",
    amount_idr: 1,
  });
  expect(r.status).toBe(422);
  expect(rc(r.teks)).toBe(RC.dataTidakValid);
  expect(jumlahBiaya(apotek)).toBe("0");
});

test("BR-4 (TD-674): Keuangan membatalkan per pendaftaran terjadwal lewat dialog; langganan berlaku tetap; E-14 partner_fee_rule_cancel", async () => {
  await keuangan.goto(`${E2E.backoffice()}/rekanan-keuangan/${lab}`);
  const bagian = keuangan.locator("section[aria-labelledby='judul-biaya-rekanan']");
  const tombol = bagian.getByRole("button", { name: /^Batalkan jadwal biaya rekanan/ });
  await expect(tombol).toHaveCount(1);
  await expect(tombol).toHaveAccessibleName(/Rp25\.000 per pendaftaran mulai/);
  await tombol.click();
  const dialog = keuangan.getByRole("alertdialog", { name: "Batalkan jadwal biaya rekanan?" });
  await dialog.getByRole("button", { name: "Kembali" }).click();
  await expect(dialog).toHaveCount(0);
  expect(jumlahBiaya(lab)).toBe("2");
  await tombol.click();
  await dialog.getByLabel("Alasan pembatalan (wajib)").fill("Nominal per pendaftaran belum disepakati");
  await foto(keuangan, "42-biaya-rekanan-batal-jadwal");
  await dialog.getByRole("button", { name: "Batalkan jadwal" }).click();
  await expect(keuangan.getByText(/Jadwal biaya rekanan Rp25\.000 per pendaftaran mulai .* dibatalkan\./)).toBeVisible();
  await expect(bagian.getByText("Rp25.000 per pendaftaran")).toHaveCount(0);
  await expect(bagian.getByText("Rp500.000 per bulan")).toBeVisible();
  expect(
    sql(E2E.dbSuperuser(), "SELECT string_agg(fee_type || ':' || (deleted_at IS NOT NULL)::text, ',' ORDER BY effective_from) FROM app.partner_fee_rule WHERE partner_id = :'p'", {
      p: lab,
    }),
  ).toBe("monthly_subscription:false,per_registration:true");
  // Langganan yang berlaku: 409 3005 lewat API, tanpa perubahan.
  const berlaku = sql(E2E.dbSuperuser(), "SELECT id FROM app.partner_fee_rule WHERE partner_id = :'p' AND deleted_at IS NULL", { p: lab });
  const r = await bff(keuangan, "POST", `/backoffice/v1/partners/${lab}/partner-fee-rules/${berlaku}/cancel`, { reason: "uji" });
  expect(r.status).toBe(409);
  expect(rc(r.teks)).toBe(RC.konflikStatus);

  let sisa = "";
  for (let i = 0; i < 30; i += 1) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa === "0") break;
    await jeda(1_000);
  }
  expect(sisa).toBe("0");
  const ev = sql(
    E2E.dbAudit(),
    "SELECT string_agg(coalesce(before_values ->> 'fee_type', '-') || ':' || coalesce(before_values ->> 'amount_idr', '-'), ',') FROM audit.audit_event WHERE event_code = 'e_14' AND action_name = 'partner_fee_rule_cancel' AND tenant_id = :'p'",
    { p: lab },
  );
  expect(ev).toBe("per_registration:25000");
});
