// US-809 AC1, AC3 (KEPUTUSAN-1310), AC4: Keuangan mengatur margin per rekanan di halaman Keuangan rekanan. Rekanan tanpa
// margin khusus menampilkan margin default; margin persen berlaku segera, margin nominal dijadwalkan; riwayat tetap ada;
// E-14 tercatat dengan nilai lama dan baru; Verifikator hanya membaca; Layanan Pelanggan ditolak 403 oleh API.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-margin.spec.ts` (stack sekali pakai), bukan oleh
// vitest atau scripts/verify.sh. Mode serial. Cuplikan desktop 1440 dan ponsel 390 hanya bila E2E_CUPLIKAN_US809 diisi.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { jeda, masuk } from "./lib/alur.ts";
import { bff, rc } from "./lib/bff.ts";
import { buatAdmin, sql } from "./lib/fixture.ts";
import { buatPaket } from "./lib/katalog.ts";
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
let rekanan = "";

async function konteksBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

async function foto(p: Page, nama: string): Promise<void> {
  const dir = process.env["E2E_CUPLIKAN_US809"];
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

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  const paket = buatPaket({ awalan: "Margin", hargaRekanan: 100_000, marginBp: null, min: 1, maks: 50, onsite: false });
  rekanan = sql(E2E.dbSuperuser(), "SELECT id FROM app.partner WHERE display_name = :'n'", { n: paket.namaRekanan });
  const [f, v, cs] = [
    await buatAdmin("keuangan-margin", ["finance"]),
    await buatAdmin("verifikator-margin", ["verifier"]),
    await buatAdmin("layanan-margin", ["customer_service"]),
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

test("MG-1: tanpa margin khusus tampil margin default; Keuangan mengatur 12,5% segera", async () => {
  await keuangan.goto(`${E2E.backoffice()}/rekanan-keuangan/${rekanan}`);
  const bagian = keuangan.getByRole("region", { name: "Margin" }).or(keuangan.locator("section[aria-labelledby='judul-margin']"));
  await expect(bagian.getByText(/memakai margin default/)).toBeVisible();
  await foto(keuangan, "30-margin-default");
  const form = keuangan.getByRole("form", { name: "Atur margin" });
  await form.getByLabel("Margin (%)").fill("120");
  await form.getByRole("button", { name: "Simpan margin" }).click();
  await expect(form.getByText(/Isi persen 0 sampai 100/)).toBeVisible();
  await form.getByLabel("Margin (%)").fill("12,5");
  await form.getByRole("button", { name: "Simpan margin" }).click();
  await expect(keuangan.getByText("Margin baru berlaku sekarang.")).toBeVisible();
  await expect(bagian.getByText("12,5% dari harga rekanan")).toBeVisible();
  await expect(bagian.getByText(/memakai margin default/)).toHaveCount(0);
});

test("MG-2: margin nominal dijadwalkan; riwayat menampilkan mendatang dan berlaku; E-14 nilai lama dan baru", async () => {
  const form = keuangan.getByRole("form", { name: "Atur margin" });
  await form.getByLabel("Jenis margin").selectOption("fixed");
  await form.getByLabel("Margin (Rp)").fill("25.000");
  await form.getByLabel("Berlaku mulai (opsional)").fill("2090-01-01T08:00");
  await form.getByRole("button", { name: "Simpan margin" }).click();
  await expect(keuangan.getByText("Margin baru tersimpan dan berlaku pada waktu yang dipilih.")).toBeVisible();
  const bagian = keuangan.locator("section[aria-labelledby='judul-margin']");
  await expect(bagian.getByText("Rp25.000 per peserta")).toBeVisible();
  await expect(bagian.getByText("Mendatang")).toBeVisible();
  await expect(bagian.getByText("Berlaku sekarang")).toBeVisible();
  await foto(keuangan, "31-margin-riwayat");
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.margin_rule WHERE partner_id = :'p'", { p: rekanan })).toBe("2");

  let sisa = "";
  for (let i = 0; i < 30; i += 1) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa === "0") break;
    await jeda(1_000);
  }
  expect(sisa).toBe("0");
  const ev = sql(
    E2E.dbAudit(),
    "SELECT string_agg(coalesce(after_values ->> 'margin_type', '') || ':' || coalesce(before_values ->> 'margin_type', '-'), ',' ORDER BY occurred_at) FROM audit.audit_event WHERE event_code = 'e_14' AND action_name = 'margin_rule_set' AND tenant_id = :'p'",
    { p: rekanan },
  );
  expect(ev).toBe("percent:-,fixed:percent");
});

test("MG-3: Verifikator hanya membaca; Layanan Pelanggan ditolak 403 tanpa baris baru", async () => {
  await verifikator.goto(`${E2E.backoffice()}/rekanan-keuangan/${rekanan}`);
  await expect(verifikator.locator("section[aria-labelledby='judul-margin']").getByText("12,5% dari harga rekanan")).toBeVisible();
  await expect(verifikator.getByRole("form", { name: "Atur margin" })).toHaveCount(0);
  for (const p of [verifikator, layanan]) {
    if (p === layanan) await layanan.goto(E2E.backoffice());
    const r = await bff(p, "POST", `/backoffice/v1/partners/${rekanan}/margin-rules`, { margin_type: "percent", percent_bp: 0 });
    expect(r.status).toBe(403);
    expect(rc(r.teks)).toBe(RC.tidakDiizinkan);
  }
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.margin_rule WHERE partner_id = :'p'", { p: rekanan })).toBe("2");
});
