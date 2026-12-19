// US-812 AC4 (PB-21, CR-013): uji ujung ke ujung tarif PPN di Back Office pada peramban sungguhan. Keuangan mengatur
// tarif yang berlaku segera lewat dialog konfirmasi, menjadwalkan tarif mendatang lalu membatalkannya dengan alasan;
// tarif 0% wajib dicentang konfirmasinya; setiap perubahan tercatat E-14 dengan nilai lama dan baru; Super Admin tidak
// melihat menu dan ditolak server. Tarif adalah nilai sintetis (bukan tarif PPN sungguhan; KEPUTUSAN-673). Tarif berlaku
// yang dipasang sama dengan tarif fixture spec lain (11%), sehingga spec pesanan korporat tidak terpengaruh.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-tarif-ppn.spec.ts` (stack sekali pakai), bukan oleh
// vitest atau scripts/verify.sh. Mode serial. Tangkapan layar desain hanya bila `E2E_TANGKAPAN=<direktori>` diisi.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { jeda, masuk } from "./lib/alur.ts";
import { bff, rc } from "./lib/bff.ts";
import { buatAdmin, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { tangkap } from "./lib/mutasi.ts";

test.describe.configure({ mode: "serial" });

const konteks: BrowserContext[] = [];
let keuangan: Page;
let superAdmin: Page;
let idKeuangan = "";
/** Waktu mendatang (WIB) unik per run supaya tidak bentrok dengan baris run lain di stack yang sama. */
const MENIT = String(new Date().getUTCMinutes()).padStart(2, "0");
const MULAI_NANTI = `2098-03-01T09:${MENIT}`;

async function konteksBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

function jumlahTarif(): number {
  return Number(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.tax_rate"));
}

/** Menunggu relay mengosongkan outbox, lalu membaca event E-14 tarif di database audit. */
async function eventTarif(aksi: string): Promise<string> {
  let sisa = "";
  for (let i = 0; i < 30; i += 1) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa === "0") break;
    await jeda(1_000);
  }
  expect(sisa).toBe("0");
  return sql(
    E2E.dbAudit(),
    "SELECT coalesce(before_values ->> 'rate_bp', '-') || '>' || coalesce(after_values ->> 'rate_bp', '-') FROM audit.audit_event WHERE event_code = 'e_14' AND action_name = :'a' AND object_type = 'tax_rate' ORDER BY seq DESC LIMIT 1",
    { a: aksi },
  );
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  const [f, s] = [await buatAdmin("keuangan-tarif", ["finance"]), await buatAdmin("super-tarif", ["super_admin"])];
  idKeuangan = f.accountId;
  keuangan = await konteksBaru(browser);
  await masuk(keuangan, E2E.backoffice(), f.akun);
  superAdmin = await konteksBaru(browser);
  await masuk(superAdmin, E2E.backoffice(), s.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("TP-1: Keuangan mengatur tarif berlaku segera lewat dialog konfirmasi; tercatat dengan pengubahnya dan E-14", async () => {
  await keuangan.goto(`${E2E.backoffice()}/pengaturan-pajak`);
  const bagian = keuangan.locator("section[aria-labelledby='judul-tarif']");
  await expect(bagian.getByRole("heading", { level: 2, name: "Tarif PPN" })).toBeVisible();
  await tangkap(keuangan, "01-tarif-ppn-awal-desktop");
  const sebelum = jumlahTarif();
  await bagian.getByLabel("Tarif PPN (%)").fill("11");
  await bagian.getByRole("button", { name: "Simpan tarif PPN" }).click();
  const dialog = keuangan.getByRole("alertdialog", { name: "Simpan tarif PPN 11%?" });
  await expect(dialog).toContainText("langsung berlaku untuk semua pesanan baru");
  await tangkap(keuangan, "02-tarif-ppn-konfirmasi-desktop");
  await dialog.getByRole("button", { name: "Simpan tarif" }).click();
  await expect(keuangan.getByText("Tarif PPN 11% berlaku sekarang untuk pesanan baru.")).toBeVisible();
  await expect(bagian.getByText("Belum diatur")).toHaveCount(0);
  await expect(bagian.locator(".rs-stat__nilai")).toHaveText("11%");
  expect(jumlahTarif()).toBe(sebelum + 1);
  expect(
    sql(
      E2E.dbSuperuser(),
      "SELECT created_by::text || ':' || rate_bp FROM app.tax_rate WHERE deleted_at IS NULL AND effective_from <= now() ORDER BY effective_from DESC LIMIT 1",
    ),
  ).toBe(`${idKeuangan}:1100`);
  expect((await eventTarif("tax_rate_set")).endsWith(">1100")).toBe(true);
});

test("TP-2: Keuangan menjadwalkan tarif mendatang; tarif sekarang tetap; jadwal dibatalkan dengan alasan (E-14)", async () => {
  const bagian = keuangan.locator("section[aria-labelledby='judul-tarif']");
  await bagian.getByLabel("Tarif PPN (%)").fill("12,5");
  await bagian.getByLabel("Berlaku mulai (opsional)").fill(MULAI_NANTI);
  await bagian.getByRole("button", { name: "Simpan tarif PPN" }).click();
  const dialog = keuangan.getByRole("alertdialog", { name: "Simpan tarif PPN 12,5%?" });
  await expect(dialog).toContainText("Sampai saat itu tarif sekarang tetap dipakai");
  await dialog.getByRole("button", { name: "Simpan tarif" }).click();
  await expect(keuangan.getByText(/Tarif PPN 12,5% tersimpan dan berlaku mulai/)).toBeVisible();
  const riwayat = bagian.getByRole("group", { name: "Riwayat tarif PPN" });
  const baris = riwayat.getByRole("listitem").filter({ hasText: "12,5%" });
  await expect(baris).toContainText("Mendatang");
  await expect(riwayat.getByRole("listitem").filter({ hasText: "Berlaku sekarang" })).toContainText("11%");
  await expect(bagian.locator(".rs-stat__nilai")).toHaveText("11%");
  expect(await eventTarif("tax_rate_set")).toBe("1100>1250");
  await tangkap(keuangan, "03-tarif-ppn-terjadwal-desktop");
  await keuangan.setViewportSize({ width: 390, height: 844 });
  await tangkap(keuangan, "04-tarif-ppn-ponsel");
  await keuangan.setViewportSize({ width: 1280, height: 800 });

  // Waktu berlaku sama untuk kedua kalinya: ditolak server 3005 tanpa baris baru.
  const sebelum = jumlahTarif();
  const r = await bff(keuangan, "POST", "/backoffice/v1/tax-rates", { rate_bp: 1_300, effective_from: `${MULAI_NANTI}:00+07:00` });
  expect([r.status, rc(r.teks)]).toEqual([409, RC.konflikStatus]);
  expect(jumlahTarif()).toBe(sebelum);

  await baris.getByRole("button", { name: /Batalkan jadwal tarif PPN 12,5%/ }).click();
  const batal = keuangan.getByRole("alertdialog", { name: "Batalkan jadwal tarif PPN?" });
  await batal.getByLabel("Alasan pembatalan (wajib)").fill("Jadwal uji dibatalkan");
  await tangkap(keuangan, "05-tarif-ppn-batal-desktop");
  await batal.getByRole("button", { name: "Batalkan jadwal" }).click();
  await expect(keuangan.getByText(/Jadwal tarif PPN 12,5% mulai .* dibatalkan\./)).toBeVisible();
  await expect(riwayat.getByRole("listitem").filter({ hasText: "12,5%" })).toHaveCount(0);
  expect(
    sql(E2E.dbSuperuser(), "SELECT deleted_by::text FROM app.tax_rate WHERE rate_bp = 1250 AND deleted_at IS NOT NULL ORDER BY deleted_at DESC LIMIT 1"),
  ).toBe(idKeuangan);
  expect(await eventTarif("tax_rate_cancel")).toBe("1250>-");
});

test("TP-3: tarif 0% wajib dicentang konfirmasinya; tanpa centang server menolak (422) tanpa baris baru", async () => {
  const bagian = keuangan.locator("section[aria-labelledby='judul-tarif']");
  await bagian.getByLabel("Tarif PPN (%)").fill("0");
  await bagian.getByRole("button", { name: "Simpan tarif PPN" }).click();
  await expect(bagian.getByText("Centang konfirmasi bila tarif PPN memang 0%.")).toBeVisible();
  await expect(keuangan.getByRole("alertdialog")).toHaveCount(0);
  await tangkap(keuangan, "06-tarif-ppn-nol-desktop");
  const sebelum = jumlahTarif();
  const r = await bff(keuangan, "POST", "/backoffice/v1/tax-rates", { rate_bp: 0, effective_from: "2098-04-01T08:00:00+07:00" });
  expect([r.status, rc(r.teks)]).toEqual([422, RC.dataTidakValid]);
  expect(r.teks).toContain("confirm_zero_rate");
  expect(jumlahTarif()).toBe(sebelum);
});

test("TP-4: Super Admin tidak melihat menu Pengaturan pajak dan ditolak server (hanya Keuangan)", async () => {
  await superAdmin.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await expect(superAdmin.locator(`a[href="/pengaturan-pajak"]`)).toHaveCount(0);
  const sebelum = jumlahTarif();
  const g = await bff(superAdmin, "GET", "/backoffice/v1/tax-rates");
  expect(g.status).toBe(403);
  const w = await bff(superAdmin, "POST", "/backoffice/v1/tax-rates", { rate_bp: 1_100 });
  expect(w.status).toBe(403);
  expect(jumlahTarif()).toBe(sebelum);
});
