// Verifikasi WhatsApp mode reverse (ADR-037, CR-062; keputusan owner Telegram 2026-12-19 10:08 dan 10:18 UTC) di
// halaman Keycloak sungguhan dengan factor-mode=reverse dan otp-relay bersumber pesan masuk simulator, realm `korporat`
// (HR) dan `pasien`:
//   - pendaftaran nomor `rs-wa-enroll` mode reverse (TD-771): nomor dibuktikan dengan pesan DARI nomor itu; pesan dari
//     nomor lain ditolak seragam dan nomor tidak terikat; "Buat kode baru" sesudah jeda, lalu pesan dari nomor itu;
//   - login: kode TIDAK tampil sebagai teks (stack E2E tanpa nomor bisnis: tanpa tautan wa.me; panel simulator); pesan
//     dari nomor lain gagal seragam dan menutup tantangan; "Buat kode baru" menjadi tombol utama (TD-773); pesan dari
//     nomor terdaftar meloloskan login.
//
// Cuplikan tinjauan visual (desktop 1440 dan ponsel 390) hanya bila E2E_CUPLIKAN_REVERSE=<direktori lokal> diisi; isinya
// data sintetis saja (empat digit terakhir nomor sintetis). Dengan direktori itu, keadaan kedaluwarsa juga difoto
// (menunggu umur tantangan 5 menit habis, satu kali di realm pasien).
//
// Pakai: E2E_WA_MODE=reverse bash scripts/e2e-korporat.sh korporat-wa-reverse.spec.ts

import { createHash, randomBytes } from "node:crypto";
import { expect, test, type Page } from "@playwright/test";
import { daftarPerusahaan, dataPerusahaan, isiLoginKeycloak, jeda } from "./lib/alur.ts";
import { tautanAksi, tungguEmail } from "./lib/email.ts";
import { atributPengguna, emailAcak, passwordAcak } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru, kirimLewatSimulator, nomorSintetis, simpanKodePemulihan, type Akun } from "./lib/mfa.ts";
import { KLIEN_PASIEN, apiPasien, badanPendaftaran, oidcPasien, tungguPenggunaPasien } from "./lib/pasien.ts";

const DIR = process.env["E2E_CUPLIKAN_REVERSE"] ?? "";
const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;
/** Bentuk token reverse (relay `reverse::ALPHABET`): tidak boleh muncul sebagai teks terlihat di halaman. */
const TOKEN = /RS-[2-9A-HJKMNP-Z]{10}/i;
/** Jeda "Buat kode baru" (ADR-037 butir 9): 30 detik. */
const JEDA_KODE_BARU = 31_000;

test.describe.configure({ mode: "serial" });
test.skip(E2E.modeWa() !== "reverse", "hanya E2E_WA_MODE=reverse");

async function foto(p: Page, nama: string): Promise<void> {
  if (DIR === "") return;
  await p.evaluate(() => document.fonts.ready);
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await jeda(400);
    await p.screenshot({ path: `${DIR}/${nama}-${l.label}.png`, fullPage: true });
  }
  await p.setViewportSize({ width: 1440, height: 900 });
}

function nomorLain(nomor: string): string {
  let lain = nomorSintetis();
  while (lain === nomor) lain = nomorSintetis();
  return lain;
}

/** Halaman kirim: hanya empat digit terakhir, token dan nomor lengkap tidak pernah tampil, tanpa tautan wa.me. */
async function periksaHalamanKirim(p: Page, nomor: string, tujuan: "login" | "enroll"): Promise<void> {
  const form = p.locator("#kc-rs-wa-kirim-form");
  await expect(form).toBeVisible();
  await expect(form).toHaveAttribute("data-rs-wa-tujuan", tujuan);
  await expect(p.locator("body")).toContainText(nomor.slice(-4));
  expect(await p.locator("body").innerText()).not.toMatch(TOKEN);
  expect(await p.content()).not.toContain(nomor);
  await expect(p.locator("#kc-rs-wa-kirim")).toHaveCount(0);
  await expect(p.locator("#kc-rs-wa-tanpa-nomor")).toBeVisible();
  await expect(p.locator("#kc-rs-wa-simulator")).toBeVisible();
}

/** Pesan seragam tidak berlaku; "Buat kode baru" tombol utama, tanpa tombol periksa dan tanpa simulator (TD-773). */
async function periksaTidakBerlaku(p: Page): Promise<void> {
  const galat = p.locator("#kc-rs-wa-kirim-form").getByRole("alert");
  await expect(galat).toContainText("Verifikasi ini tidak berlaku lagi");
  await expect(galat).not.toContainText(/nomor lain|pengirim|kedaluwarsa/i);
  await expect(p.locator("#kc-rs-wa-simulator")).toHaveCount(0);
  await expect(p.locator("#kc-login")).toHaveCount(0);
  await expect(p.locator("#kc-rs-wa-restart")).toHaveClass(/rs-tombol--utama|pf-m-primary/);
}

/**
 * Aktivasi dari tautan email dengan pendaftaran nomor mode reverse: halaman kirim tujuan enroll, satu pesan dari nomor
 * lain (ditolak, nomor tidak terikat), jeda, "Buat kode baru", lalu pesan dari nomor yang didaftarkan.
 */
async function aktivasiReverse(p: Page, akun: Akun, realm: string, awalan: string): Promise<void> {
  let negatif = false;
  const sudah = new Set<string>();
  for (let i = 0; i < 16; i++) {
    await p.waitForLoadState("load");
    const enroll = p.locator("#kc-rs-wa-enroll-form");
    const kirim = p.locator("#kc-rs-wa-kirim-form");
    if (await p.locator("#kc-passwd-update-form").isVisible()) {
      await p.locator("#password-new").fill(akun.password);
      await p.locator("#password-confirm").fill(akun.password);
      await jeda();
      await p.locator("#kc-passwd-update-form").locator('[type="submit"]').first().click();
    } else if (await enroll.isVisible()) {
      const langkah = (await enroll.getAttribute("data-rs-wa-step")) ?? "";
      if (!sudah.has(langkah)) await foto(p, `${awalan}-enroll-${langkah}`);
      sudah.add(langkah);
      await jeda();
      if (langkah === "input") {
        await expect(p.locator("#kc-rs-wa-send")).toHaveText(/Lanjut ke verifikasi WhatsApp/);
        akun.nomorWa = nomorSintetis();
        await enroll.locator('input[name="phone"]').fill(akun.nomorWa);
        await p.locator("#kc-rs-wa-send").click();
      } else if (langkah === "confirm") {
        await expect(p.locator("#kc-rs-wa-send")).toHaveText(/Lanjut ke verifikasi WhatsApp/);
        await p.locator("#kc-rs-wa-send").click();
      } else if (langkah === "offer") {
        await p.locator("#kc-rs-wa-codes").click();
      } else {
        throw new Error(`langkah pendaftaran tak terduga di mode reverse: ${langkah}`);
      }
      await expect(p.locator(`#kc-rs-wa-enroll-form[data-rs-wa-step="${langkah}"]`)).toHaveCount(0);
    } else if (await kirim.isVisible()) {
      const nomor = akun.nomorWa;
      if (nomor === null) throw new Error("halaman kirim enroll tanpa nomor");
      await periksaHalamanKirim(p, nomor, "enroll");
      await expect(p.locator("#kc-rs-wa-edit")).toBeVisible();
      if (!negatif) {
        negatif = true;
        await foto(p, `${awalan}-enroll-kirim`);
        await kirimLewatSimulator(p, nomorLain(nomor));
        await periksaTidakBerlaku(p);
        const a = (await atributPengguna(realm, akun.email)) ?? {};
        expect(a["rs_wa_phone"], "pesan dari nomor lain tidak mengikat nomor").toBeUndefined();
        await foto(p, `${awalan}-enroll-tidak-berlaku`);
        await jeda(JEDA_KODE_BARU);
        await p.locator("#kc-rs-wa-restart").click();
        await expect(p.locator("#kc-rs-wa-simulator")).toBeVisible();
      }
      await kirimLewatSimulator(p, nomor);
      await expect(kirim).toBeHidden();
    } else if (await p.locator("#kc-recovery-codes-settings-form").isVisible()) {
      await jeda();
      await simpanKodePemulihan(p, akun);
    } else if ((await p.locator('a[href*="action-token"]').count()) > 0) {
      await jeda();
      await p.locator('a[href*="action-token"]').first().click();
    } else {
      break;
    }
  }
  expect(negatif, "halaman kirim enroll tampil").toBe(true);
  const a = (await atributPengguna(realm, akun.email)) ?? {};
  expect(a["rs_wa_phone"], "nomor terikat sesudah pesan dari nomor itu").toEqual([akun.nomorWa]);
  expect(a["rs_wa_phone_pending"]).toBeUndefined();
}

/** Halaman login reverse: tantangan, pesan dari nomor lain, buat kode baru sesudah jeda, lalu pesan dari nomor benar. */
async function loginReverse(p: Page, akun: Akun, awalan: string, kedaluwarsa: boolean): Promise<void> {
  const nomor = akun.nomorWa;
  if (nomor === null) throw new Error("akun tanpa nomor WhatsApp");
  await periksaHalamanKirim(p, nomor, "login");
  await expect(p.locator("#kc-rs-wa-edit")).toHaveCount(0);
  await foto(p, `${awalan}-login-menunggu`);

  await kirimLewatSimulator(p, nomorLain(nomor));
  await periksaTidakBerlaku(p);
  await foto(p, `${awalan}-login-tidak-berlaku`);

  await jeda(JEDA_KODE_BARU);
  await p.locator("#kc-rs-wa-restart").click();
  await expect(p.locator("#kc-rs-wa-simulator")).toBeVisible();
  expect(await p.locator("body").innerText()).not.toMatch(TOKEN);

  if (kedaluwarsa && DIR !== "") {
    // Umur tantangan 5 menit habis (ADR-037 butir 3): pesan seragam yang sama, Buat kode baru tombol utama.
    await jeda(301_000);
    await p.locator("#kc-login").click();
    await periksaTidakBerlaku(p);
    await foto(p, `${awalan}-login-kedaluwarsa`);
    await jeda(JEDA_KODE_BARU);
    await p.locator("#kc-rs-wa-restart").click();
    await expect(p.locator("#kc-rs-wa-simulator")).toBeVisible();
  }
  await kirimLewatSimulator(p, nomor);
}

test("korporat: daftar nomor dan login reverse; kode tersembunyi, pengirim salah ditolak seragam", async ({ browser }) => {
  test.setTimeout(900_000);
  const data = dataPerusahaan("V");
  const akun = akunBaru(data.emailHr, passwordAcak());
  const daftar = await browser.newContext({ locale: "id-ID", viewport: { width: 1440, height: 900 } });
  const p0 = await daftar.newPage();
  await p0.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(p0, data);
  const email = await tungguEmail(akun.email, new Set());
  await p0.goto(tautanAksi(email));
  await aktivasiReverse(p0, akun, "korporat", "korporat");
  await daftar.close();

  const k = await browser.newContext({ locale: "id-ID", viewport: { width: 1440, height: 900 } });
  const p = await k.newPage();
  await p.goto(`${E2E.korporat()}/auth/login`);
  await isiLoginKeycloak(p, akun);
  await loginReverse(p, akun, "korporat", false);
  await expect(p.locator("#kc-rs-wa-kirim-form")).toBeHidden();
  await expect(p).toHaveURL(new RegExp(`^${E2E.korporat().replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}`));
  await k.close();
});

test("pasien: daftar nomor (nomor dari formulir) dan login reverse; keadaan kedaluwarsa", async ({ browser }) => {
  test.setTimeout(1_200_000);
  const akun = akunBaru(emailAcak("pasien-reverse"), passwordAcak());
  akun.nomorWa = nomorSintetis();
  const r = await apiPasien("POST", "/patient/v1/registrations", undefined, await badanPendaftaran(akun, "Sari Reverse Sintetis"));
  expect(r.status, r.teks).toBe(202);
  await tungguPenggunaPasien(akun.email);
  const email = await tungguEmail(akun.email, new Set());
  const k = await browser.newContext({ locale: "id-ID", viewport: { width: 1440, height: 900 } });
  const p = await k.newPage();
  await p.goto(tautanAksi(email));
  await aktivasiReverse(p, akun, "pasien", "pasien");

  const verifier = randomBytes(48).toString("base64url");
  const q = new URLSearchParams({
    client_id: KLIEN_PASIEN,
    response_type: "code",
    redirect_uri: E2E.pasienRedirect(),
    scope: "openid",
    code_challenge: createHash("sha256").update(verifier).digest("base64url"),
    code_challenge_method: "S256",
    state: randomBytes(16).toString("base64url"),
  });
  const selesai = p.waitForResponse((x) => (x.headers()["location"] ?? "").startsWith(E2E.pasienRedirect()), { timeout: 900_000 });
  await p.goto(`${oidcPasien("auth")}?${q.toString()}`);
  await isiLoginKeycloak(p, akun);
  await loginReverse(p, akun, "pasien", true);
  const lokasi = new URL((await selesai).headers()["location"] ?? "");
  expect(lokasi.searchParams.get("code") ?? "", "kode otorisasi terbit sesudah pesan dari nomor terdaftar").not.toBe("");
  await k.close();
});
