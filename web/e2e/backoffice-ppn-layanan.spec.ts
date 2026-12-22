// TD-341 (CR-047 Paket 1, KEPUTUSAN-674, KEPUTUSAN-1140, KEPUTUSAN-1141): Keuangan menandai jenis layanan kena atau
// bebas PPN dari halaman Master jenis layanan di Back Office. Keuangan membuka halaman lewat menu, melihat tanda
// "Belum ditandai Keuangan", menandai Kena PPN lalu Bebas PPN lewat dialog; database dan E-14 (nilai sebelum/sesudah)
// sesuai. Keuangan tidak melihat formulir tulis master (milik Super Admin). Super Admin tanpa Keuangan tidak melihat
// "Atur PPN" dan API menolak 403 tanpa perubahan; Verifikator tidak punya menu dan halaman hanya membaca.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-ppn-layanan.spec.ts` (stack sekali pakai), bukan oleh
// vitest atau scripts/verify.sh. Mode serial. Cuplikan desktop 1440 dan ponsel 390 hanya bila E2E_CUPLIKAN_TD341 diisi.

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
let superAdmin: Page;
let verifikator: Page;
let jenis = "";
let nama = "";

async function konteksBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

async function foto(p: Page, berkas: string): Promise<void> {
  const dir = process.env["E2E_CUPLIKAN_TD341"];
  if (dir === undefined || dir === "") return;
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' }).catch(() => undefined);
  await p.evaluate(() => document.fonts.ready);
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await jeda(500);
    await p.screenshot({ path: `${dir}/${berkas}-${l.label}.png`, fullPage: true });
  }
  await p.setViewportSize({ width: 1440, height: 900 });
}

const tanda = (): string =>
  sql(E2E.dbSuperuser(), "SELECT coalesce(tax_treatment, '-') FROM app.service_type WHERE id = :'j'", { j: jenis });

async function auditTerkirim(): Promise<void> {
  let sisa = "";
  for (let i = 0; i < 30; i += 1) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa === "0") break;
    await jeda(1_000);
  }
  expect(sisa).toBe("0");
}

/** Baris tabel master untuk jenis layanan uji (nama unik per run). */
const baris = (p: Page) => p.getByRole("table", { name: "Jenis layanan di master" }).getByRole("row").filter({ hasText: nama });

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  const hex = randomBytes(3).toString("hex");
  jenis = uuidv7();
  nama = `Panel lab PPN ${hex}`;
  // Jenis layanan sintetis belum ditandai PPN (NULL = belum dapat dipesan, KEPUTUSAN-1140).
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.service_type (id, code, name, description, package_kind, tax_treatment)
       VALUES (:'j', :'kode', :'nama', 'Isi paket sintetis E2E', 'mass_lab', NULL);`,
    { j: jenis, kode: `lab_ppn_${hex}`, nama },
  );
  const [f, s, v] = [
    await buatAdmin("keuangan-ppn", ["finance"]),
    await buatAdmin("super-ppn", ["super_admin"]),
    await buatAdmin("verifikator-ppn", ["verifier"]),
  ];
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

test("LP-1: Keuangan membuka Master jenis layanan dari menu, tanpa formulir tulis master; jenis baru belum ditandai", async () => {
  // CR-063 (TD-1043): Master jenis layanan milik aplikasi Umum.
  await keuangan.goto(`${E2E.backoffice()}/aplikasi/umum`);
  // Tab menu Keuangan banyak: tautan bisa berada di panel "Lainnya" (TD-658).
  const tautan = keuangan.getByRole("navigation").getByRole("link", { name: /Master jenis layanan/ });
  if ((await tautan.count()) === 0) await keuangan.getByRole("navigation").getByRole("button", { name: /^Lainnya/ }).click();
  await tautan.first().click();
  await expect(keuangan).toHaveURL(/\/layanan-master$/);
  await expect(baris(keuangan)).toHaveCount(1);
  await expect(baris(keuangan).getByText("Belum ditandai Keuangan")).toBeVisible();
  await expect(keuangan.getByRole("form", { name: "Tambah jenis layanan" })).toHaveCount(0);
  await expect(baris(keuangan).getByRole("button", { name: `Ubah ${nama}` })).toHaveCount(0);
  await expect(baris(keuangan).getByRole("button", { name: `Hapus ${nama}` })).toHaveCount(0);
  await foto(keuangan, "50-master-layanan-keuangan");
});

test("LP-2: Keuangan menandai Kena PPN lalu Bebas PPN lewat dialog; simpan tanpa pilihan ditolak; DB dan E-14 sebelum/sesudah", async () => {
  await baris(keuangan).getByRole("button", { name: `Atur PPN ${nama}` }).click();
  const dialog = keuangan.getByRole("dialog", { name: `Atur PPN ${nama}` });
  await expect(dialog.getByText("Belum ditandai Keuangan")).toBeVisible();
  await dialog.getByRole("button", { name: "Simpan tanda PPN" }).click();
  await expect(dialog.getByText("Pilih Kena PPN atau Bebas PPN.")).toBeVisible();
  expect(tanda()).toBe("-");
  await dialog.getByRole("radio", { name: "Kena PPN" }).check();
  await foto(keuangan, "51-master-layanan-dialog-ppn");
  await dialog.getByRole("button", { name: "Simpan tanda PPN" }).click();
  await expect(keuangan.getByText(`Tanda PPN ${nama} disimpan: Kena PPN.`)).toBeVisible();
  await expect(dialog).toHaveCount(0);
  await expect(baris(keuangan).getByText("Kena PPN")).toBeVisible();
  expect(tanda()).toBe("taxable");

  // Batal tidak mengubah apa pun.
  await baris(keuangan).getByRole("button", { name: `Atur PPN ${nama}` }).click();
  await expect(dialog.getByRole("radio", { name: "Kena PPN" })).toBeChecked();
  await dialog.getByRole("radio", { name: "Bebas PPN" }).check();
  await dialog.getByRole("button", { name: "Batal" }).click();
  await expect(dialog).toHaveCount(0);
  expect(tanda()).toBe("taxable");

  await baris(keuangan).getByRole("button", { name: `Atur PPN ${nama}` }).click();
  await dialog.getByRole("radio", { name: "Bebas PPN" }).check();
  await dialog.getByRole("button", { name: "Simpan tanda PPN" }).click();
  await expect(keuangan.getByText(`Tanda PPN ${nama} disimpan: Bebas PPN.`)).toBeVisible();
  await expect(baris(keuangan).getByText("Bebas PPN")).toBeVisible();
  expect(tanda()).toBe("exempt");
  await foto(keuangan, "52-master-layanan-ppn-tersimpan");

  await auditTerkirim();
  const ev = sql(
    E2E.dbAudit(),
    "SELECT string_agg(coalesce(before_values ->> 'tax_treatment', '-') || '>' || coalesce(after_values ->> 'tax_treatment', '-'), ',' ORDER BY occurred_at) FROM audit.audit_event WHERE event_code = 'e_14' AND action_name = 'service_type_tax_treatment_set' AND object_id = :'j'",
    { j: jenis },
  );
  expect(ev).toBe("->taxable,taxable>exempt");
});

test("LP-3: Super Admin tanpa Keuangan tidak melihat Atur PPN dan API 403 tanpa perubahan; Verifikator tanpa menu dan hanya membaca", async () => {
  await superAdmin.goto(`${E2E.backoffice()}/layanan-master`);
  await expect(baris(superAdmin)).toHaveCount(1);
  await expect(baris(superAdmin).getByRole("button", { name: `Ubah ${nama}` })).toBeVisible();
  await expect(baris(superAdmin).getByRole("button", { name: `Atur PPN ${nama}` })).toHaveCount(0);
  const r = await bff(superAdmin, "PUT", `/backoffice/v1/service-types/${jenis}/tax-treatment`, { tax_treatment: "taxable" });
  expect(r.status).toBe(403);
  expect(rc(r.teks)).toBe(RC.tidakDiizinkan);
  expect(tanda()).toBe("exempt");

  await verifikator.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await expect(verifikator.getByRole("heading", { level: 1 })).toBeVisible();
  await expect(verifikator.getByRole("navigation").getByRole("link", { name: /Master jenis layanan/ })).toHaveCount(0);
  await verifikator.goto(`${E2E.backoffice()}/layanan-master`);
  await expect(baris(verifikator)).toHaveCount(1);
  await expect(baris(verifikator).getByRole("button")).toHaveCount(0);
  await expect(verifikator.getByRole("form", { name: "Tambah jenis layanan" })).toHaveCount(0);
  const r2 = await bff(verifikator, "PUT", `/backoffice/v1/service-types/${jenis}/tax-treatment`, { tax_treatment: "taxable" });
  expect(r2.status).toBe(403);
  expect(tanda()).toBe("exempt");
});
