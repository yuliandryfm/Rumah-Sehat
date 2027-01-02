// US-208 AC1, AC2, AC5 (TD-102; ADR-030 langkah 5): Super Admin mengundang admin baru dari layar Kelola admin, worker
// IdP membuat pengguna realm `admin` di Keycloak dan mengirim email undangan (verifikasi email, kata sandi, TOTP wajib),
// admin baru mengaktifkan akun lewat tautan email dan masuk ke back office; Super Admin lalu menonaktifkan akun itu:
// akses backend tertutup seketika (KU-10), worker IdP menonaktifkan pengguna Keycloak, dan login ulang ditolak.
// Negatif: Konten tidak dapat mengundang (403), email kembar ditolak di form.
// TD-653 (`[USER]` 2026-12-12 "A", KA-4): Super Admin membatalkan undangan yang belum diterima; tautan email undangan
// lama tidak dapat dipakai, worker IdP menghapus pengguna Keycloak lalu akun, email dapat diundang lagi; pembatalan
// kedua 409 `3005`; Konten tidak dapat membatalkan (403 `2003`); audit E-10 tanpa email atau nama.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-kelola-admin.spec.ts` (stack sekali pakai;
// KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Cuplikan desktop 1440 dan ponsel 390 hanya bila
// E2E_CUPLIKAN_US208 diisi.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { aktivasiDariEmail, isiLoginKeycloak, jeda, masuk } from "./lib/alur.ts";
import { tautanAksi, tungguEmail } from "./lib/email.ts";
import { bff, rc } from "./lib/bff.ts";
import { buatAdmin, emailAcak, passwordAcak, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru, selesaikanMfa, type Akun } from "./lib/mfa.ts";

test.describe.configure({ mode: "serial" });

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

const konteks: BrowserContext[] = [];
let superAdmin: Page;
let baru: Page;
/** ID akun Super Admin pelaku (CR-063: uji ganti aplikasi akun sendiri). */
let idSuperAdmin: string;
let akunUndangan: Akun;
const NAMA = "Rina Kontenuji";

async function konteksBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

/** Cuplikan halaman di dua lebar (pola backoffice-perusahaan.spec.ts); dialog terbuka ikut terfoto. */
async function foto(p: Page, nama: string): Promise<void> {
  const dir = process.env["E2E_CUPLIKAN_US208"];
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

function statusAkun(email: string): string {
  return sql(E2E.dbSuperuser(), "SELECT status FROM app.account WHERE lower(email) = lower(:'email') AND deleted_at IS NULL", { email });
}

async function tungguStatus(email: string, harap: string, batasMs = 90_000): Promise<void> {
  const akhir = Date.now() + batasMs;
  let s = "";
  while (Date.now() < akhir) {
    s = statusAkun(email);
    if (s === harap) return;
    await jeda(1_000);
  }
  throw new Error(`status akun tidak menjadi ${harap} (terakhir ${s})`);
}

const baris = (nama: string) => superAdmin.getByRole("row", { name: new RegExp(nama) });

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  const sa = await buatAdmin("super-admin-kelola", ["super_admin"]);
  idSuperAdmin = sa.accountId;
  superAdmin = await konteksBaru(browser);
  await masuk(superAdmin, E2E.backoffice(), sa.akun);
  akunUndangan = akunBaru(emailAcak("admin-undangan"), passwordAcak());
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("KA-1: Super Admin mengundang admin Konten; akun tampil Undangan diproses lalu Menunggu aktivasi", async () => {
  test.setTimeout(180_000);
  // CR-063: Kelola admin milik aplikasi Umum.
  await superAdmin.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await superAdmin.getByRole("navigation").getByRole("link", { name: "Kelola admin" }).click();
  await expect(superAdmin.getByRole("heading", { level: 1, name: "Kelola admin" })).toBeVisible();
  await superAdmin.getByRole("button", { name: "Tambah admin" }).click();
  const dialog = superAdmin.getByRole("dialog", { name: "Tambah admin" });
  await dialog.getByRole("button", { name: "Kirim undangan" }).click();
  await expect(dialog.getByText("Masukkan alamat email kerja yang valid.")).toBeVisible();
  // TD-2898: galat sisi klien memindahkan fokus ke isian bergalat pertama.
  await expect(dialog.getByLabel("Email kerja")).toBeFocused();
  await foto(superAdmin, "20-tambah-admin-galat");
  await dialog.getByLabel("Email kerja").fill(akunUndangan.email);
  await dialog.getByLabel("Nama lengkap").fill(NAMA);
  await dialog.getByLabel("Konten").check();
  await dialog.getByLabel("Situs Ruang Sehat").check();
  await foto(superAdmin, "21-tambah-admin-isi");
  await dialog.getByRole("button", { name: "Kirim undangan" }).click();
  await expect(superAdmin.getByText(/sedang diproses/)).toBeVisible();
  await expect(dialog).toBeHidden();
  // Proses api hanya mencatat niat; worker IdP membuat pengguna Keycloak dan mengirim email.
  await tungguStatus(akunUndangan.email, "pending_activation");
  await superAdmin.reload();
  await expect(baris(NAMA).getByText("Menunggu aktivasi")).toBeVisible();
  await foto(superAdmin, "22-daftar-menunggu-aktivasi");

  // Email kembar: ditolak di dialog, tanpa akun kedua.
  await superAdmin.getByRole("button", { name: "Tambah admin" }).click();
  await dialog.getByLabel("Email kerja").fill(akunUndangan.email.toUpperCase());
  await dialog.getByLabel("Nama lengkap").fill("Kembar Datauji");
  await dialog.getByLabel("Keuangan").check();
  await dialog.getByLabel("Umum").check();
  await dialog.getByRole("button", { name: "Kirim undangan" }).click();
  await expect(dialog.getByText("Email ini sudah dipakai akun admin lain.")).toBeVisible();
  await foto(superAdmin, "23-email-kembar");
  await dialog.getByRole("button", { name: "Batal" }).click();
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.account WHERE lower(email) = lower(:'email')", { email: akunUndangan.email })).toBe("1");
});

test("KA-2: admin baru mengaktifkan akun dari email (kata sandi + TOTP) lalu masuk ke back office", async ({ browser }) => {
  test.setTimeout(240_000);
  baru = await konteksBaru(browser);
  await aktivasiDariEmail(baru, akunUndangan, new Set());
  expect(akunUndangan.totpKunci).not.toBeNull();
  await baru.goto(`${E2E.backoffice()}/auth/login`);
  if (await baru.locator("#kc-form-login").isVisible().catch(() => false)) {
    await isiLoginKeycloak(baru, akunUndangan);
    await selesaikanMfa(baru, akunUndangan);
  }
  await baru.waitForURL((u) => u.origin === new URL(E2E.backoffice()).origin, { timeout: 30_000 });
  await tungguStatus(akunUndangan.email, "active");
  // CR-063: admin dengan satu aplikasi (Situs Ruang Sehat) langsung masuk ke beranda aplikasinya.
  await baru.goto(E2E.backoffice());
  await baru.waitForURL(/\/aplikasi\/situs$/);
  await expect(baru.getByRole("navigation").getByRole("link", { name: "Kelola admin" })).toHaveCount(0);
  // Konten bukan Super Admin: undangan lewat API ditolak 403.
  const r = await bff(baru, "POST", "/backoffice/v1/admin-accounts", { email: emailAcak("tidak-boleh"), full_name: "X", sub_roles: ["content"], apps: ["general"] });
  expect(r.status).toBe(403);
  expect(rc(r.teks)).toBe(RC.tidakDiizinkan);
  // TD-653: Konten juga tidak dapat membatalkan undangan (kebijakan rute Super Admin).
  const b = await bff(baru, "POST", "/backoffice/v1/admin-accounts/0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b/cancel-invitation");
  expect(b.status).toBe(403);
  expect(rc(b.teks)).toBe(RC.tidakDiizinkan);
});

test("KA-3: Super Admin menonaktifkan admin itu; akses langsung tertutup dan login ulang ditolak Keycloak", async () => {
  test.setTimeout(180_000);
  await superAdmin.reload();
  await expect(baris(NAMA).getByText(/^\W*Aktif$/).first()).toBeVisible();
  await superAdmin.getByRole("button", { name: `Nonaktifkan ${NAMA}` }).click();
  const dialog = superAdmin.getByRole("alertdialog", { name: `Nonaktifkan ${NAMA}?` });
  await dialog.getByRole("button", { name: "Nonaktifkan akun" }).click();
  await expect(dialog.getByText(/Alasan wajib diisi/)).toBeVisible();
  await dialog.getByLabel("Alasan (wajib)").fill("Kontrak kerja berakhir");
  await foto(superAdmin, "24-nonaktifkan-alasan");
  await dialog.getByRole("button", { name: "Nonaktifkan akun" }).click();
  await expect(superAdmin.getByText(new RegExp(`Akun ${NAMA} dinonaktifkan`))).toBeVisible();
  await expect(baris(NAMA).getByText(/^\W*Nonaktif$/).first()).toBeVisible();
  await foto(superAdmin, "25-daftar-sesudah-nonaktif");
  expect(statusAkun(akunUndangan.email)).toBe("inactive");

  // KU-10: sesi BFF yang masih ada ditolak API seketika.
  const r = await bff(baru, "GET", "/backoffice/v1/me");
  expect([401, 403]).toContain(r.status);

  // Worker IdP menonaktifkan pengguna Keycloak: login baru tidak sampai ke back office.
  const akhir = Date.now() + 90_000;
  let selesai = "";
  while (Date.now() < akhir) {
    selesai = sql(
      E2E.dbSuperuser(),
      `SELECT s.status FROM app.idp_provisioning_intent i JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id
         JOIN app.account a ON a.id = i.account_id WHERE lower(a.email) = lower(:'email') AND i.operation = 'disable_user'`,
      { email: akunUndangan.email },
    );
    if (selesai === "succeeded") break;
    await jeda(1_000);
  }
  expect(selesai).toBe("succeeded");
  await baru.context().clearCookies();
  await baru.goto(`${E2E.backoffice()}/auth/login`);
  await isiLoginKeycloak(baru, akunUndangan);
  await expect(baru.locator("#input-error, .kc-feedback-text, [class*='alert-error']").first()).toBeVisible();
  expect(new URL(baru.url()).origin).not.toBe(new URL(E2E.backoffice()).origin);

  // Audit E-10 pembuatan dan penonaktifan tanpa email atau nama.
  let sisa = "";
  for (let i = 0; i < 30; i += 1) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa === "0") break;
    await jeda(1_000);
  }
  expect(sisa).toBe("0");
  const id = sql(E2E.dbSuperuser(), "SELECT id FROM app.account WHERE lower(email) = lower(:'email')", { email: akunUndangan.email });
  const aksi = sql(E2E.dbAudit(), "SELECT string_agg(action_name, ',' ORDER BY occurred_at) FROM audit.audit_event WHERE object_id = :'id' AND event_code = 'e_10'", { id });
  expect(aksi).toContain("admin_account_created");
  expect(aksi).toContain("admin_account_deactivated");
  const isi = sql(E2E.dbAudit(), "SELECT coalesce(string_agg((to_jsonb(e) - 'prev_hash' - 'event_hash')::text, E'\\n'), '') FROM audit.audit_event e WHERE object_id = :'id'", { id });
  expect(isi.includes(akunUndangan.email)).toBe(false);
  expect(isi.includes(NAMA)).toBe(false);
  expect(isi.includes("Kontrak kerja berakhir")).toBe(false);
});

test("KA-4: Super Admin membatalkan undangan yang belum diterima; tautan lama tidak berlaku dan email dapat diundang lagi", async ({ browser }) => {
  test.setTimeout(300_000);
  const nama = "Dewi Keuanganuji";
  const email = emailAcak("admin-batal");
  // CR-063: Kelola admin milik aplikasi Umum.
  await superAdmin.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await superAdmin.getByRole("navigation").getByRole("link", { name: "Kelola admin" }).click();
  await superAdmin.getByRole("button", { name: "Tambah admin" }).click();
  const tambah = superAdmin.getByRole("dialog", { name: "Tambah admin" });
  await tambah.getByLabel("Email kerja").fill(email);
  await tambah.getByLabel("Nama lengkap").fill(nama);
  await tambah.getByLabel("Keuangan").check();
  await tambah.getByLabel("Umum").check();
  await tambah.getByRole("button", { name: "Kirim undangan" }).click();
  await expect(tambah).toBeHidden();
  await tungguStatus(email, "pending_activation");
  const undangan = await tungguEmail(email);
  await superAdmin.reload();
  await expect(baris(nama).getByText("Menunggu aktivasi")).toBeVisible();
  await foto(superAdmin, "26-daftar-undangan-terkirim");

  await superAdmin.getByRole("button", { name: `Batalkan undangan ${nama}` }).click();
  const dialog = superAdmin.getByRole("alertdialog", { name: `Batalkan undangan untuk ${nama}?` });
  await expect(dialog.getByText(/langsung tidak berlaku/)).toBeVisible();
  await foto(superAdmin, "27-batalkan-undangan-konfirmasi");
  await dialog.getByRole("button", { name: "Batalkan undangan" }).click();
  await expect(superAdmin.getByText(new RegExp(`Undangan untuk ${nama} dibatalkan`))).toBeVisible();
  await expect(dialog).toBeHidden();
  const id = sql(E2E.dbSuperuser(), "SELECT id FROM app.account WHERE lower(email) = lower(:'email')", { email });
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.rs_admin_role WHERE account_id = :'id' AND deleted_at IS NULL", { id })).toBe("0");
  await foto(superAdmin, "28-daftar-sesudah-batal");

  // Worker IdP menghapus pengguna Keycloak undangan, lalu akun dihapus lunak (email bebas).
  const akhir = Date.now() + 90_000;
  let hapus = "";
  while (Date.now() < akhir) {
    hapus = sql(E2E.dbSuperuser(), "SELECT coalesce(delete_reason, '') FROM app.account WHERE id = :'id'", { id });
    if (hapus === "admin_invitation_cancelled") break;
    await jeda(1_000);
  }
  expect(hapus).toBe("admin_invitation_cancelled");
  await superAdmin.reload();
  await expect(baris(nama)).toHaveCount(0);

  // Tautan email undangan lama tidak membawa ke formulir kata sandi.
  const lama = await konteksBaru(browser);
  await lama.goto(tautanAksi(undangan));
  await lama.waitForLoadState("load");
  await expect(lama.locator("#kc-passwd-update-form")).toHaveCount(0);
  await expect(lama.locator("#kc-totp-settings-form")).toHaveCount(0);

  // Pembatalan kedua: 409 3005.
  const kedua = await bff(superAdmin, "POST", `/backoffice/v1/admin-accounts/${id}/cancel-invitation`);
  expect(kedua.status).toBe(409);
  expect(rc(kedua.teks)).toBe(RC.konflikStatus);

  // Email yang sama dapat diundang lagi.
  await superAdmin.getByRole("button", { name: "Tambah admin" }).click();
  await tambah.getByLabel("Email kerja").fill(email);
  await tambah.getByLabel("Nama lengkap").fill(nama);
  await tambah.getByLabel("Konten").check();
  await tambah.getByLabel("Situs Ruang Sehat").check();
  await tambah.getByRole("button", { name: "Kirim undangan" }).click();
  await expect(tambah).toBeHidden();
  await tungguStatus(email, "pending_activation");

  // Audit E-10 pembatalan (sukses dan gagal) tanpa email atau nama.
  let sisa = "";
  for (let i = 0; i < 30; i += 1) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa === "0") break;
    await jeda(1_000);
  }
  expect(sisa).toBe("0");
  const hasil = sql(
    E2E.dbAudit(),
    "SELECT string_agg(outcome, ',' ORDER BY occurred_at) FROM audit.audit_event WHERE object_id = :'id' AND action_name = 'admin_invitation_cancelled'",
    { id },
  );
  expect(hasil).toBe("success,failure");
  const isi = sql(E2E.dbAudit(), "SELECT coalesce(string_agg((to_jsonb(e) - 'prev_hash' - 'event_hash')::text, E'\\n'), '') FROM audit.audit_event e WHERE object_id = :'id'", { id });
  expect(isi.includes(email)).toBe(false);
  expect(isi.includes(nama)).toBe(false);
});

test("KA-6 (CR-063): Super Admin mengganti aplikasi Back Office admin lain lewat dialog; akun sendiri dan pilihan kosong ditolak", async () => {
  const staf = await buatAdmin("ka-aplikasi", ["finance"]);
  const id = staf.accountId;
  const nama = "Sari Aplikasiuji";
  sql(E2E.dbSuperuser(), "UPDATE app.account SET full_name = :'nama' WHERE id = :'id'", { nama, id });
  await superAdmin.goto(`${E2E.backoffice()}/kelola-admin`);
  await expect(baris(nama).getByRole("list", { name: `Aplikasi ${nama}` })).toHaveText("Semua aplikasi");
  await superAdmin.getByRole("button", { name: `Ubah aplikasi ${nama}` }).click();
  const dialog = superAdmin.getByRole("dialog", { name: `Aplikasi ${nama}` });
  for (const label of ["Aplikasi Pasien", "Aplikasi Tenaga Kesehatan", "Web Korporat", "Portal Rekanan", "Situs Ruang Sehat"]) await dialog.getByLabel(label).uncheck();
  await foto(superAdmin, "30-ubah-aplikasi");
  await dialog.getByRole("button", { name: "Simpan aplikasi" }).click();
  await expect(superAdmin.getByText(new RegExp(`Aplikasi ${nama} diperbarui`))).toBeVisible();
  await expect(dialog).toBeHidden();
  expect(sql(E2E.dbSuperuser(), "SELECT string_agg(app, ',' ORDER BY app) FROM app.rs_admin_app_access WHERE account_id = :'id' AND deleted_at IS NULL", { id })).toBe("general");
  await expect(baris(nama).getByRole("list", { name: `Aplikasi ${nama}` })).toHaveText("Umum");
  await foto(superAdmin, "31-daftar-aplikasi");
  // Negatif lewat BFF (cookie sesi + CSRF): akun sendiri 409; pilihan kosong 422.
  const s1 = await bff(superAdmin, "PUT", `/backoffice/v1/admin-accounts/${idSuperAdmin}/apps`, { apps: ["general"] });
  expect(s1.status).toBe(409);
  const s2 = await bff(superAdmin, "PUT", `/backoffice/v1/admin-accounts/${id}/apps`, { apps: [] });
  expect(s2.status).toBe(422);
});
