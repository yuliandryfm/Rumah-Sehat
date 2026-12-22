// US-103 AC6 realm `admin` (F1-T79, CR-017; KEPUTUSAN-585, KEPUTUSAN-630): admin Ruang Sehat mengubah password dari
// Back Office di peramban sungguhan, lewat BFF (`/auth/login?action=update-password`) dan required action Keycloak
// `UPDATE_PASSWORD` dengan autentikasi ulang wajib (password saat ini + TOTP) setiap kali.
//
//   KA-P1  AC6 butir 1, 2, 4, 5: dari avatar ke Keamanan akun, Ubah password → Keycloak meminta password saat ini dan
//          kode TOTP walau sesi SSO masih aktif → formulir password baru dengan "keluar dari perangkat lain" tercentang
//          → kembali ke Back Office dengan pesan berhasil; sesi perangkat ini tetap berjalan, sesi Back Office di
//          perangkat lain berakhir (API 401), password lama ditolak, password baru dapat dipakai; E-04
//          `password_changed` tercatat tanpa email atau password.
//   KA-P2  AC6 butir 3 + negatif: password saat ini yang salah tidak membuka formulir password baru; Batal → kembali
//          dengan pesan dibatalkan, sesi tetap; autentikasi ulang diminta lagi pada percobaan kedua; ulangan berbeda dan
//          password di bawah kebijakan ditolak di formulir; password tidak berubah. Catatan perilaku Keycloak 26.8.2:
//          kiriman yang lolos pemeriksaan ulangan mengakhiri sesi lain sebelum pemeriksaan kebijakan.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-keamanan-akun.spec.ts` (stack sekali pakai;
// KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Mode serial. Data sintetis. Cuplikan layar opsional:
// E2E_CUPLIKAN=<direktori lokal> (tanpa password atau kode di layar yang difoto).

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { isiLoginKeycloak, jeda, masuk } from "./lib/alur.ts";
import { sqlAudit, tungguRelayAudit } from "./lib/audit.ts";
import { bff } from "./lib/bff.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin, passwordAcak } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { selesaikanMfa, type Akun } from "./lib/mfa.ts";

test.describe.configure({ mode: "serial" });

const konteks: BrowserContext[] = [];
let akun: Akun;
let idAkun = "";
/** Perangkat yang dipakai mengubah password. */
let pIni: Page;
/** "Perangkat lain" dengan sesi Back Office sendiri. */
let pLain: Page;

async function halamanBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  konteks.push(k);
  return k.newPage();
}

/** Formulir autentikasi ulang Keycloak: password saat ini (isian nama pengguna hanya diisi bila dirender). */
async function isiPasswordUlang(p: Page, password: string): Promise<void> {
  await expect(p.locator("#kc-form-login #password")).toBeVisible();
  const nama = p.locator("#kc-form-login #username");
  if (await nama.isVisible()) await nama.fill(akun.email);
  await p.locator("#kc-form-login #password").fill(password);
  await jeda();
  await p.locator("#kc-login").click();
}

/** Dari Back Office: avatar → Keamanan akun → Ubah password, sampai halaman Keycloak tampil. */
async function mulaiUbahPassword(p: Page): Promise<void> {
  await p.goto(`${E2E.backoffice()}/`);
  await p.getByRole("link", { name: new RegExp(`^Keamanan akun: ${akun.email.replace(/[.+]/g, "\\$&")}`) }).click();
  await expect(p.getByRole("heading", { level: 1, name: "Keamanan akun" })).toBeVisible();
  await p.getByRole("link", { name: "Ubah password" }).click();
  await p.waitForURL((u) => u.origin === new URL(E2E.keycloak()).origin, { timeout: 30_000 });
}

/** Kembali dari Keycloak ke Keamanan akun dengan hasil `account_action` yang diharapkan. */
async function keKeamananAkun(p: Page, hasil: "success" | "cancelled" | "error"): Promise<void> {
  await p.waitForURL((u) => u.origin === new URL(E2E.backoffice()).origin && u.pathname === "/keamanan-akun", { timeout: 30_000 });
  expect(new URL(p.url()).searchParams.get("account_action")).toBe(hasil);
}

/** Sesi Back Office halaman `p` berakhir (API 401) paling lama 2 menit (pencabutan dari event LOGOUT Keycloak). */
async function tunggu401(p: Page): Promise<void> {
  let status = 0;
  for (let i = 0; i < 120 && status !== 401; i++) {
    status = (await bff(p, "GET", "/backoffice/v1/me")).status;
    if (status !== 401) await jeda(1_000);
  }
  expect(status, "sesi perangkat lain berakhir").toBe(401);
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(240_000);
  const a = await buatAdmin("keamanan-akun", ["auditor"], ["general"]);
  akun = a.akun;
  idAkun = a.accountId;
  pIni = await halamanBaru(browser);
  await masuk(pIni, E2E.backoffice(), akun);
  pLain = await halamanBaru(browser);
  await masuk(pLain, E2E.backoffice(), akun);
  expect((await bff(pLain, "GET", "/backoffice/v1/me")).status).toBe(200);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("KA-P2: password saat ini salah, Batal, ulangan berbeda, dan kebijakan password tidak mengubah password", async ({ browser }) => {
  test.setTimeout(300_000);
  // Password saat ini salah: formulir password baru tidak terbuka.
  await mulaiUbahPassword(pIni);
  await cuplik(pIni, "ka-p2-01-autentikasi-ulang");
  await isiPasswordUlang(pIni, `${akun.password}salah`);
  await expect(pIni.locator("#kc-form-login #password")).toBeVisible();
  await expect(pIni.locator("#kc-passwd-update-form")).toHaveCount(0);

  // Password benar + TOTP → formulir password baru dengan "keluar dari perangkat lain" tercentang; Batal tanpa
  // mengirim → kembali dengan pesan dibatalkan, sesi ini dan sesi perangkat lain tetap.
  await isiPasswordUlang(pIni, akun.password);
  await selesaikanMfa(pIni, akun);
  const form = pIni.locator("#kc-passwd-update-form");
  await expect(form).toBeVisible();
  await expect(form.locator('input[name="logout-sessions"]')).toBeChecked();
  await cuplik(pIni, "ka-p2-02-formulir-password-baru");
  await jeda();
  await form.locator("#kc-cancel").click();
  await keKeamananAkun(pIni, "cancelled");
  await expect(pIni.getByRole("status").filter({ hasText: "Ubah password dibatalkan" })).toBeVisible();
  await cuplik(pIni, "ka-p2-03-dibatalkan");
  expect((await bff(pIni, "GET", "/backoffice/v1/me")).status).toBe(200);
  expect((await bff(pLain, "GET", "/backoffice/v1/me")).status).toBe(200);

  // Autentikasi ulang diminta lagi (setiap kali, maxAuthAge 0). Ulangan berbeda dan password di bawah kebijakan
  // (kurang dari 8 karakter, NFR-SEC-03 realm admin) ditolak di formulir; lalu Batal.
  await mulaiUbahPassword(pIni);
  await isiPasswordUlang(pIni, akun.password);
  await selesaikanMfa(pIni, akun);
  await expect(form).toBeVisible();
  // Hanya pesan galat yang tampil (wadah galat kosong keycloak.v2 selalu ada tetapi tersembunyi).
  const galat = pIni.locator("[id^='input-error']:visible, .kc-feedback-text:visible, [class*='alert-error']:visible").first();
  await form.locator('input[name="password-new"]').fill(passwordAcak());
  await form.locator('input[name="password-confirm"]').fill(passwordAcak());
  await jeda();
  await form.locator("#kc-submit").click();
  await expect(form).toBeVisible();
  await expect(galat).toBeVisible();
  await expect(form.locator('input[name="password-confirm"]')).toHaveAttribute("aria-invalid", "true");
  await form.locator('input[name="password-new"]').fill("Ab1!");
  await form.locator('input[name="password-confirm"]').fill("Ab1!");
  await jeda();
  await form.locator("#kc-submit").click();
  await expect(form).toBeVisible();
  await expect(galat).toBeVisible();
  // Pesan kebijakan tampil sebagai pesan formulir (bukan per isian), jadi diperiksa lewat `galat` saja.
  await cuplik(pIni, "ka-p2-04-ditolak-kebijakan");
  await jeda();
  await form.locator("#kc-cancel").click();
  await keKeamananAkun(pIni, "cancelled");
  expect((await bff(pIni, "GET", "/backoffice/v1/me")).status).toBe(200);

  // Password tetap yang lama: perangkat baru masuk dengan password itu.
  const pCek = await halamanBaru(browser);
  await masuk(pCek, E2E.backoffice(), akun);
  expect((await bff(pCek, "GET", "/backoffice/v1/me")).status).toBe(200);
  // Perilaku Keycloak 26.8.2 (UpdatePassword.processAction): sesi lain diakhiri setelah ulangan cocok dan SEBELUM
  // pemeriksaan kebijakan, jadi kiriman yang ditolak kebijakan dengan kotak tercentang tetap mengakhiri sesi perangkat
  // lain. Perangkat lain masuk lagi untuk KA-P1.
  await tunggu401(pLain);
  await masuk(pLain, E2E.backoffice(), akun);
  expect((await bff(pLain, "GET", "/backoffice/v1/me")).status).toBe(200);
});

test("KA-P1: ubah password berhasil; sesi ini tetap, sesi perangkat lain berakhir, password lama ditolak, E-04", async ({ browser }) => {
  test.setTimeout(300_000);
  const lama = akun.password;
  const baru = passwordAcak();
  await mulaiUbahPassword(pIni);
  // Autentikasi ulang wajib walau sesi SSO aktif (maxAuthAge 0).
  await isiPasswordUlang(pIni, lama);
  await selesaikanMfa(pIni, akun);
  const form = pIni.locator("#kc-passwd-update-form");
  await expect(form).toBeVisible();
  await expect(form.locator('input[name="logout-sessions"]')).toBeChecked();
  await form.locator('input[name="password-new"]').fill(baru);
  await form.locator('input[name="password-confirm"]').fill(baru);
  await jeda();
  await form.locator("#kc-submit").click();
  await keKeamananAkun(pIni, "success");
  await expect(pIni.getByRole("status").filter({ hasText: "Password berhasil diubah" })).toBeVisible();
  await cuplik(pIni, "ka-p1-01-berhasil");
  akun.password = baru;

  // Sesi perangkat ini tetap berjalan.
  expect((await bff(pIni, "GET", "/backoffice/v1/me")).status).toBe(200);

  // Sesi Back Office di perangkat lain berakhir: LOGOUT Keycloak → pencabutan sesi aplikasi (paling lambat 2 menit).
  await tunggu401(pLain);
  expect((await bff(pIni, "GET", "/backoffice/v1/me")).status).toBe(200);

  // Password lama ditolak (pesan seragam, tetap di Keycloak); password baru dapat dipakai.
  const pUji = await halamanBaru(browser);
  await pUji.goto(`${E2E.backoffice()}/auth/login`);
  await isiLoginKeycloak(pUji, { ...akun, password: lama });
  await expect(pUji.locator("#input-error, .kc-feedback-text, [class*='alert-error']").first()).toBeVisible();
  expect(new URL(pUji.url()).origin).not.toBe(new URL(E2E.backoffice()).origin);
  await pUji.context().clearCookies();
  await masuk(pUji, E2E.backoffice(), akun);
  expect((await bff(pUji, "GET", "/backoffice/v1/me")).status).toBe(200);

  // E-04 password_changed dengan aktor akun ini, tanpa email atau password di event.
  let n = "0";
  for (let i = 0; i < 60 && n === "0"; i++) {
    await tungguRelayAudit();
    n = sqlAudit(
      "SELECT count(*) FROM audit.audit_event WHERE object_id = :'id' AND event_code = 'e_04' AND action_name = 'password_changed'",
      { id: idAkun },
    );
    if (n === "0") await jeda(1_000);
  }
  expect(Number(n)).toBeGreaterThanOrEqual(1);
  const isi = sqlAudit(
    "SELECT coalesce(string_agg((to_jsonb(e) - 'prev_hash' - 'event_hash')::text, E'\\n'), '') FROM audit.audit_event e WHERE object_id = :'id'",
    { id: idAkun },
  );
  expect(isi.includes(akun.email)).toBe(false);
  expect(isi.includes(lama)).toBe(false);
  expect(isi.includes(baru)).toBe(false);
});
