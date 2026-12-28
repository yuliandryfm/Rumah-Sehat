// US-1916 AC2 (TD-642) dan reaktivasi TD-51: Verifikator menonaktifkan perusahaan Aktif dari panel Daftar perusahaan
// dengan alasan wajib; HR perusahaan itu yang sedang masuk langsung ditolak (401 2004, BFF mengakhiri sesi; KU-10);
// riwayat status tampil di panel; E-10 tercatat tanpa isi alasan. Pengaktifan kembali membuka akses HR lagi, dan ditolak
// 3116 bila NIB-nya sudah dipakai perusahaan Aktif lain ([USER] Q22 = A). Sub-peran lain (Keuangan) 403.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-status-perusahaan.spec.ts` (stack sekali pakai;
// KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Mode serial. Data sintetis (domain `uji.invalid`,
// NIB/NPWP acak). Cuplikan desktop 1440 dan ponsel 390 hanya bila E2E_CUPLIKAN_US1916 diisi.

import { randomBytes } from "node:crypto";
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import {
  LABEL_DOKUMEN,
  aktivasiDariEmail,
  daftarPerusahaan,
  dataPerusahaan,
  jeda,
  masuk,
  masukPertama,
  unggahDokumen,
  type DataPerusahaan,
} from "./lib/alur.ts";
import { tungguRelayAudit, sqlAudit } from "./lib/audit.ts";
import { bff, rc, statusSesi } from "./lib/bff.ts";
import { buatAdmin, passwordAcak, sql, uuidv7 } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru, type Akun } from "./lib/mfa.ts";

test.describe.configure({ mode: "serial" });

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

const ALASAN = "Permintaan tertulis direksi perusahaan, surat nomor uji 17";
const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let verifikator: Page;
let keuangan: Page;
let hrHalaman: Page;
let hrAkun: Akun;
let data: DataPerusahaan;
let idPerusahaan: string;

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

/** Cuplikan halaman penuh di dua lebar (pola backoffice-perusahaan.spec.ts). */
async function foto(p: Page, nama: string): Promise<void> {
  const dir = process.env["E2E_CUPLIKAN_US1916"];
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

/** Panel detail perusahaan `nama` di menu Daftar perusahaan Verifikator. */
async function bukaPanel(nama: string) {
  await verifikator.goto(`${E2E.backoffice()}/perusahaan`);
  await verifikator.getByLabel("Nama badan usaha atau NIB").fill(nama);
  await verifikator.getByRole("button", { name: "Cari" }).click();
  await verifikator.getByRole("button", { name: `Buka ${nama}` }).click();
  const panel = verifikator.getByRole("region", { name: "Detail perusahaan" });
  await expect(panel.getByRole("heading", { name: nama })).toBeVisible();
  return panel;
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(900_000);
  const v = await buatAdmin("verifikator-status", ["verifier"]);
  verifikator = await konteksBaru(browser);
  await masuk(verifikator, E2E.backoffice(), v.akun);
  const k = await buatAdmin("keuangan-status", ["finance"]);
  keuangan = await konteksBaru(browser);
  await masuk(keuangan, E2E.backoffice(), k.akun);

  // Perusahaan mendaftar sendiri lewat web korporat, HR masuk, dokumen lengkap, lalu disetujui Verifikator (Aktif).
  data = dataPerusahaan("S");
  hrAkun = akunBaru(data.emailHr, passwordAcak());
  hrHalaman = await konteksBaru(browser, true);
  await hrHalaman.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(hrHalaman, data);
  await aktivasiDariEmail(hrHalaman, hrAkun, emailTerpakai);
  await masukPertama(hrHalaman, E2E.korporat(), hrAkun);
  await hrHalaman.goto(`${E2E.korporat()}/verifikasi`);
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(hrHalaman, label, 80 + i * 30);
  await verifikator.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await verifikator.getByRole("button", { name: `Buka pengajuan ${data.namaBadan}` }).click();
  await verifikator.getByRole("region", { name: "Detail perusahaan" }).getByRole("button", { name: "Setujui" }).click();
  await expect(verifikator.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();
  idPerusahaan = sql(E2E.dbSuperuser(), "SELECT id FROM app.corporate_client WHERE nib = :'nib' AND deleted_at IS NULL", { nib: data.nib });
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("NP-1: Verifikator menonaktifkan perusahaan dengan alasan wajib; HR yang sedang masuk langsung ditolak 2004 dan sesinya berakhir", async () => {
  // HR aktif dilayani sebelum penonaktifan.
  const sebelum = await bff(hrHalaman, "GET", "/v1/corporate/me");
  expect(sebelum.status, sebelum.teks).toBe(200);

  const panel = await bukaPanel(data.namaBadan);
  await expect(panel.getByText("Menonaktifkan perusahaan langsung menutup akses semua HR")).toBeVisible();
  await foto(verifikator, "20-panel-aktif");
  await panel.getByRole("button", { name: "Nonaktifkan perusahaan" }).click();
  const dialog = verifikator.getByRole("alertdialog", { name: `Nonaktifkan ${data.namaBadan}?` });
  await expect(dialog.getByText(/Pesanan dan tagihan berjalan tidak dibatalkan/)).toBeVisible();
  // Alasan kosong ditolak di layar tanpa permintaan ke server.
  await dialog.getByRole("button", { name: "Nonaktifkan" }).click();
  await expect(dialog.getByText(/Alasan wajib diisi/)).toBeVisible();
  await foto(verifikator, "21-dialog-nonaktifkan");
  expect(sql(E2E.dbSuperuser(), "SELECT status FROM app.corporate_client WHERE id = :'id'", { id: idPerusahaan })).toBe("active");
  await dialog.getByLabel("Alasan (wajib)").fill(ALASAN);
  await dialog.getByRole("button", { name: "Nonaktifkan" }).click();
  await expect(panel.getByText(/Perusahaan dinonaktifkan. Semua HR perusahaan ini kini ditolak/)).toBeVisible();
  await expect(panel.getByText("Nonaktif", { exact: true }).first()).toBeVisible();
  const riwayat = panel.getByRole("list", { name: `Riwayat status ${data.namaBadan}` });
  await expect(riwayat.getByText("Dinonaktifkan")).toBeVisible();
  await expect(riwayat.getByText(ALASAN)).toBeVisible();
  await expect(panel.getByRole("button", { name: "Aktifkan kembali" })).toBeVisible();
  await foto(verifikator, "22-panel-nonaktif");

  // KU-10: permintaan berikutnya HR ditolak 401 2004 dan BFF mengakhiri sesinya.
  const r = await bff(hrHalaman, "GET", "/v1/corporate/me");
  expect(r.status).toBe(401);
  expect(rc(r.teks)).toBe(RC.akunNonaktif);
  expect(await statusSesi(hrHalaman)).toBe(401);

  // E-10 tercatat tanpa isi alasan, NIB, atau NPWP.
  await tungguRelayAudit();
  expect(
    sqlAudit("SELECT count(*) FROM audit.audit_event WHERE event_code = 'e_10' AND action_name = 'corporate_client_deactivated' AND tenant_id = :'t'", {
      t: idPerusahaan,
    }),
  ).toBe("1");
  const isiAudit = sqlAudit(
    "SELECT coalesce(string_agg((to_jsonb(e) - 'prev_hash' - 'event_hash')::text, E'\\n'), '') FROM audit.audit_event e WHERE tenant_id = :'t'",
    { t: idPerusahaan },
  );
  for (const s of [ALASAN, data.nib, data.npwp]) expect(isiAudit.includes(s)).toBe(false);
});

test("NP-2: Keuangan tidak dapat mengubah status perusahaan (403, tanpa efek)", async () => {
  for (const aksi of ["deactivate", "reactivate"]) {
    const r = await bff(keuangan, "POST", `/backoffice/v1/corporate-clients/${idPerusahaan}/${aksi}`, { reason: ALASAN });
    expect(r.status).toBe(403);
    expect(rc(r.teks)).toBe(RC.tidakDiizinkan);
  }
  const r = await bff(keuangan, "GET", `/backoffice/v1/corporate-clients/${idPerusahaan}/status-changes`);
  expect(r.status).toBe(403);
  expect(r.teks).not.toContain(ALASAN);
  expect(sql(E2E.dbSuperuser(), "SELECT status FROM app.corporate_client WHERE id = :'id'", { id: idPerusahaan })).toBe("inactive");
});

test("NP-3: pengaktifan kembali membuka lagi akses HR; riwayat dua baris", async ({ browser }) => {
  const panel = await bukaPanel(data.namaBadan);
  await panel.getByRole("button", { name: "Aktifkan kembali" }).click();
  const dialog = verifikator.getByRole("dialog", { name: `Aktifkan kembali ${data.namaBadan}?` });
  await dialog.getByLabel("Alasan (wajib)").fill("Perusahaan menyelesaikan kewajiban administrasi");
  await dialog.getByRole("button", { name: "Aktifkan kembali" }).click();
  await expect(panel.getByText(/Perusahaan aktif kembali/)).toBeVisible();
  const riwayat = panel.getByRole("list", { name: `Riwayat status ${data.namaBadan}` });
  await expect(riwayat.getByRole("listitem")).toHaveCount(2);
  await expect(riwayat.getByText("Diaktifkan kembali")).toBeVisible();

  // HR masuk lagi (konteks baru) dan dilayani.
  const hrBaru = await konteksBaru(browser);
  await masuk(hrBaru, E2E.korporat(), hrAkun);
  const r = await bff(hrBaru, "GET", "/v1/corporate/me");
  expect(r.status, r.teks).toBe(200);
});

test("NP-4: pengaktifan kembali ditolak bila NIB sudah dipakai perusahaan Aktif lain; status tetap Nonaktif", async () => {
  const hex = randomBytes(3).toString("hex").toUpperCase();
  const nib = String(9_300_000_000_000 + randomBytes(4).readUInt32BE(0));
  const lama = { id: uuidv7(), nama: `PT Status Lama ${hex}` };
  for (const [id, nama, status] of [
    [lama.id, lama.nama, "inactive"],
    [uuidv7(), `PT Status Baru ${hex}`, "active"],
  ] as const) {
    sql(
      E2E.dbSuperuser(),
      `INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin)
         VALUES (:'id', :'nama', :'nib', :'npwp', 'Jl. Uji Status No. 3', '0210000003', :'status', 'self_registered');`,
      { id, nama, nib, npwp: `98${nib}`, status },
    );
  }
  const panel = await bukaPanel(lama.nama);
  await panel.getByRole("button", { name: "Aktifkan kembali" }).click();
  const dialog = verifikator.getByRole("dialog", { name: `Aktifkan kembali ${lama.nama}?` });
  await dialog.getByLabel("Alasan (wajib)").fill("Uji NIB ganda");
  await dialog.getByRole("button", { name: "Aktifkan kembali" }).click();
  await expect(dialog.getByText(/NIB perusahaan ini sudah dipakai perusahaan Aktif lain/)).toBeVisible();
  await foto(verifikator, "23-aktifkan-nib-dipakai");
  await dialog.getByRole("button", { name: "Batal" }).click();
  expect(sql(E2E.dbSuperuser(), "SELECT status FROM app.corporate_client WHERE id = :'id'", { id: lama.id })).toBe("inactive");
  expect(await verifikator.content()).not.toContain(nib);
});

// trace: TD-2620 (standar TD-2501): di ponsel panel Detail perusahaan turun ke bawah tabel; sesudah Buka panel digulir
// ke layar dan nama perusahaan menerima fokus, halaman tidak melebar.
test("NP-5 (TD-2620): di 390 px panel Detail perusahaan digulir ke layar dan nama perusahaan difokus", async () => {
  await verifikator.setViewportSize({ width: 390, height: 844 });
  try {
    await verifikator.goto(`${E2E.backoffice()}/perusahaan`);
    await verifikator.getByLabel("Nama badan usaha atau NIB").fill(data.namaBadan);
    await verifikator.getByRole("button", { name: "Cari" }).click();
    const buka = verifikator.getByRole("button", { name: `Buka ${data.namaBadan}` });
    await buka.scrollIntoViewIfNeeded();
    await buka.click();
    const panel = verifikator.getByRole("region", { name: "Detail perusahaan" });
    const judul = panel.getByRole("heading", { level: 2, name: data.namaBadan });
    await expect(judul).toBeFocused();
    await expect(judul).toBeInViewport();
    // Gulir halus selesai: awal panel berada di atas layar (scroll-margin-top), bukan sekadar terlihat sebagian.
    await expect.poll(async () => (await panel.boundingBox())?.y ?? 999, { timeout: 5_000 }).toBeLessThan(60);
    expect(await verifikator.evaluate(() => document.documentElement.scrollWidth), "halaman melebar di 390 px").toBeLessThanOrEqual(390);
    const dir = process.env["E2E_CUPLIKAN_US1916"] ?? "";
    if (dir !== "") await verifikator.screenshot({ path: `${dir}/daftar-perusahaan-sesudah-buka-ponsel.png` });
  } finally {
    await verifikator.setViewportSize({ width: 1440, height: 900 });
  }
});
