// US-208 AC8, US-1003 bagian admin (TC-US-208-26, TC-US-208-27): Super Admin memberi sub-peran sensitif dari layar
// Kelola admin (aplikasi Umum); layar menampilkan catatan bahwa pemberian diberitahukan lewat email, dan API
// menjadwalkan satu job `notification_admin_email` per Super Admin dan Auditor aktif di transaksi yang sama. Negatif:
// sub-peran tidak sensitif, pencabutan, Super Admin nonaktif, dan admin sub-peran lain tidak menerima; payload job
// tanpa alamat email atau nama.
//
// Stack e2e tidak mengisi NOTICE_* sehingga pekerja email admin mati (gagal-tertutup) dan job tetap `queued`: test
// memeriksa baris job (pola KEPUTUSAN-1362); isi email diuji di tests/identity_admin_sensitive_notice.rs.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-pemberitahuan-sub-peran.spec.ts`. Cuplikan desktop
// 1440 dan ponsel 390 hanya bila E2E_CUPLIKAN diisi.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { jeda, masuk } from "./lib/alur.ts";
import { buatAdmin, emailAcak, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";

test.describe.configure({ mode: "serial" });

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

const CATATAN = /diberitahukan lewat email ke semua Super Admin dan Auditor aktif/;

const konteks: BrowserContext[] = [];
let superAdmin: Page;
const id: Record<"sa" | "sa2" | "auditor" | "saNonaktif" | "konten" | "sasaran", string> = {
  sa: "",
  sa2: "",
  auditor: "",
  saNonaktif: "",
  konten: "",
  sasaran: "",
};
/** Akhiran unik per putaran agar nama baris tabel tidak bentrok dengan data e2e lain. */
const AKHIR = Date.now().toString(36).slice(-5);
const NAMA_SASARAN = `Sasaran Peran ${AKHIR}`;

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

function ubahNama(akun: string, nama: string): void {
  sql(E2E.dbSuperuser(), "UPDATE app.account SET full_name = :'nama' WHERE id = :'akun'", { akun, nama });
}

/** Penerima job email admin untuk baris pemberian `peran` yang masih berlaku milik `akun` (urut, dipisah koma). */
function penerima(akun: string, peran: string): string[] {
  const s = sql(
    E2E.dbSuperuser(),
    `SELECT coalesce(string_agg(j.payload ->> 'account_id', ',' ORDER BY j.payload ->> 'account_id'), '')
       FROM app.job j JOIN app.rs_admin_role r ON r.id::text = j.payload ->> 'subject_id'
      WHERE j.job_type = 'notification_admin_email' AND r.account_id = :'akun' AND r.sub_role = :'peran' AND r.deleted_at IS NULL`,
    { akun, peran },
  );
  return s === "" ? [] : s.split(",");
}

/** Jumlah seluruh job email admin untuk baris pemberian apa pun milik `akun`. */
function semuaJob(akun: string): number {
  return Number(
    sql(
      E2E.dbSuperuser(),
      `SELECT count(*) FROM app.job j JOIN app.rs_admin_role r ON r.id::text = j.payload ->> 'subject_id'
        WHERE j.job_type = 'notification_admin_email' AND r.account_id = :'akun'`,
      { akun },
    ),
  );
}

/** Payload job email admin milik `akun` (teks JSON digabung) untuk memastikan tanpa email/nama. */
function payload(akun: string): string {
  return sql(
    E2E.dbSuperuser(),
    `SELECT coalesce(string_agg(j.payload::text, ' '), '') FROM app.job j
       JOIN app.rs_admin_role r ON r.id::text = j.payload ->> 'subject_id'
      WHERE j.job_type = 'notification_admin_email' AND r.account_id = :'akun'`,
    { akun },
  );
}

function periksaPenerima(daftar: readonly string[]): void {
  expect(new Set(daftar).size, "satu job per penerima").toBe(daftar.length);
  for (const wajib of [id.sa, id.sa2, id.auditor]) expect(daftar).toContain(wajib);
  for (const bukan of [id.saNonaktif, id.konten, id.sasaran]) expect(daftar).not.toContain(bukan);
}

async function bukaKelolaAdmin(): Promise<void> {
  await superAdmin.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await superAdmin.getByRole("navigation").getByRole("link", { name: "Kelola admin" }).click();
  await expect(superAdmin.getByRole("heading", { level: 1, name: "Kelola admin" })).toBeVisible();
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  const sa = await buatAdmin("sa-pemberitahuan", ["super_admin"]);
  id.sa = sa.accountId;
  id.sa2 = (await buatAdmin("sa2-pemberitahuan", ["super_admin"])).accountId;
  id.auditor = (await buatAdmin("auditor-pemberitahuan", ["auditor"])).accountId;
  id.saNonaktif = (await buatAdmin("sa-nonaktif-pemberitahuan", ["super_admin"])).accountId;
  sql(E2E.dbSuperuser(), "UPDATE app.account SET status = 'inactive', status_changed_at = now() WHERE id = :'akun'", {
    akun: id.saNonaktif,
  });
  id.konten = (await buatAdmin("konten-pemberitahuan", ["content"])).accountId;
  id.sasaran = (await buatAdmin("sasaran-pemberitahuan", ["customer_service"])).accountId;
  ubahNama(id.sa, `Super Admin Pelaku ${AKHIR}`);
  ubahNama(id.sasaran, NAMA_SASARAN);
  superAdmin = await konteksBaru(browser);
  await masuk(superAdmin, E2E.backoffice(), sa.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("PS-1: memberi Keuangan menampilkan catatan pemberitahuan dan menjadwalkan email ke Super Admin dan Auditor aktif", async () => {
  test.setTimeout(120_000);
  await bukaKelolaAdmin();
  await superAdmin.getByRole("button", { name: `Ubah sub-peran ${NAMA_SASARAN}` }).click();
  const form = superAdmin.getByRole("form", { name: `Ubah sub-peran ${NAMA_SASARAN}` });
  await expect(form.getByText(CATATAN)).toBeHidden();
  await form.getByLabel("Keuangan").check();
  await expect(form.getByText("Pemberian sub-peran Keuangan diberitahukan lewat email ke semua Super Admin dan Auditor aktif.")).toBeVisible();
  await form.getByLabel("Keuangan").scrollIntoViewIfNeeded();
  await foto(superAdmin, "30-ubah-sub-peran-catatan");
  await form.getByRole("button", { name: "Simpan" }).click();
  await expect(superAdmin.getByText(`Sub-peran ${NAMA_SASARAN} diperbarui.`)).toBeVisible();
  await foto(superAdmin, "31-ubah-sub-peran-tersimpan");

  periksaPenerima(penerima(id.sasaran, "finance"));
  const isi = payload(id.sasaran);
  expect(isi).not.toContain("@");
  expect(isi).not.toContain(NAMA_SASARAN);
  expect(isi).toContain('"event": "admin_sensitive_role_granted"');
});

test("PS-2: sub-peran tidak sensitif dan pencabutan tidak menjadwalkan email; catatan tidak tampil", async () => {
  test.setTimeout(120_000);
  const sebelum = semuaJob(id.sasaran);
  await bukaKelolaAdmin();
  await superAdmin.getByRole("button", { name: `Ubah sub-peran ${NAMA_SASARAN}` }).click();
  const form = superAdmin.getByRole("form", { name: `Ubah sub-peran ${NAMA_SASARAN}` });
  // Keuangan dicabut, Konten (tidak sensitif) diberikan.
  await form.getByLabel("Keuangan").uncheck();
  await form.getByLabel("Konten").check();
  await expect(form.getByText(CATATAN)).toBeHidden();
  await form.getByRole("button", { name: "Simpan" }).click();
  await expect(superAdmin.getByText(`Sub-peran ${NAMA_SASARAN} diperbarui.`)).toBeVisible();
  expect(semuaJob(id.sasaran)).toBe(sebelum);
  expect(sql(E2E.dbSuperuser(), "SELECT string_agg(sub_role, ',' ORDER BY sub_role) FROM app.rs_admin_role WHERE account_id = :'akun' AND deleted_at IS NULL", { akun: id.sasaran })).toBe(
    "content,customer_service",
  );
});

test("PS-3: mengundang admin Petugas PDP menjadwalkan email per pemberian sensitif, Layanan Pelanggan tidak", async () => {
  test.setTimeout(120_000);
  const email = emailAcak("undangan-pdp");
  await bukaKelolaAdmin();
  await superAdmin.getByRole("button", { name: "Tambah admin" }).click();
  const dialog = superAdmin.getByRole("dialog", { name: "Tambah admin" });
  await dialog.getByLabel("Email kerja").fill(email);
  await dialog.getByLabel("Nama lengkap").fill(`Calon PDP ${AKHIR}`);
  await dialog.getByLabel("Layanan Pelanggan").check();
  await expect(dialog.getByText(CATATAN)).toBeHidden();
  await dialog.getByLabel("Petugas PDP").check();
  await expect(dialog.getByText("Pemberian sub-peran Petugas PDP diberitahukan lewat email ke semua Super Admin dan Auditor aktif.")).toBeVisible();
  await dialog.getByLabel("Umum").check();
  await foto(superAdmin, "32-tambah-admin-catatan");
  await dialog.getByRole("button", { name: "Kirim undangan" }).click();
  await expect(superAdmin.getByText(/sedang diproses/)).toBeVisible();
  const akun = sql(E2E.dbSuperuser(), "SELECT id FROM app.account WHERE lower(email) = lower(:'email') AND deleted_at IS NULL", { email });
  expect(akun).not.toBe("");
  periksaPenerima(penerima(akun, "privacy_officer"));
  expect(penerima(akun, "customer_service")).toEqual([]);
  expect(payload(akun)).not.toContain("@");
});
