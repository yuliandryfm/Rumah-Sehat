// Langkah faktor kedua di halaman Keycloak (KHUSUS E2E).
//
// Dua realm, dua faktor kedua (realm sebagai kode, infra/keycloak/realms/*.json):
// - `admin` (backoffice): TOTP + kode pemulihan, tidak berubah.
// - `korporat` (HR): password + kode WhatsApp sejak A32-T6/TD-204 (ADR-032). Kode datang dari otp-relay pengirim
//   `static` di stack E2E sekali pakai (TD-200, TD-189): kode tetap acak per run dari scripts/e2e-korporat.sh
//   (`E2E_OTP_CODE`), tidak pernah dicetak. Pendaftaran nomor (required action `rs-wa-enroll`) menawarkan kode pemulihan
//   sesudah nomor terdaftar; kode pemulihan hanya lewat "Coba cara lain" dari layar kode WhatsApp.
// Seluruh langkah faktor kedua E2E sengaja hanya ada di berkas ini (KEPUTUSAN-817, TD-189).

import { createHmac, randomInt } from "node:crypto";
import { expect, type Locator, type Page } from "@playwright/test";
import { E2E } from "./lingkungan.ts";

/** Akun uji (sintetis). Rahasia hanya di memori proses test; tidak pernah dicetak atau dilampirkan ke laporan. */
export interface Akun {
  readonly email: string;
  password: string;
  /** Teks `totpSecret` formulir Configure OTP Keycloak (kunci HMAC apa adanya, lihat kc_http.py). Realm `admin`. */
  totpKunci: string | null;
  /** Nomor WhatsApp sintetis yang didaftarkan lewat `rs-wa-enroll` (realm `korporat`), bentuk simpan +62. */
  nomorWa: string | null;
  /** Kode pemulihan yang tampil sekali saat pendaftaran faktor kedua. */
  kodePemulihan: string[];
  /** Langkah waktu TOTP terakhir yang dipakai: Keycloak menolak kode yang sama dipakai ulang. */
  langkahTerakhir: number;
}

export function akunBaru(email: string, password: string): Akun {
  return { email, password, totpKunci: null, nomorWa: null, kodePemulihan: [], langkahTerakhir: -1 };
}

/**
 * Nomor sintetis acak bentuk simpan +62812xxxxxxxx (pola `nomor_uji` keycloak_check.py): satu per akun agar batas per
 * nomor otp-relay tidak tercapai. Pengirim `static` tidak mengirim apa pun ke WhatsApp.
 */
export function nomorSintetis(): string {
  let s = "+62812";
  for (let i = 0; i < 8; i++) s += String(randomInt(10));
  return s;
}

/** RFC 6238 TOTP SHA1 enam digit, sama dengan web/packages/bff-auth/src/testing/keycloak.ts. */
function totp(kunci: string, langkah: number): string {
  const buf = Buffer.alloc(8);
  buf.writeBigUInt64BE(BigInt(langkah));
  const mac = createHmac("sha1", Buffer.from(kunci, "utf8")).update(buf).digest();
  const o = (mac[mac.length - 1] ?? 0) & 0x0f;
  return String((mac.readUInt32BE(o) & 0x7fffffff) % 1_000_000).padStart(6, "0");
}

/** Kode TOTP untuk langkah waktu yang belum pernah dipakai akun ini (menunggu langkah berikutnya bila perlu). */
async function kodeBaru(akun: Akun): Promise<string> {
  if (akun.totpKunci === null) throw new Error("akun belum punya TOTP");
  for (;;) {
    const sekarang = Math.floor(Date.now() / 30_000);
    // Hindari batas langkah (kode bisa kedaluwarsa saat dikirim) dan kode yang sudah dipakai.
    const sisaMs = (sekarang + 1) * 30_000 - Date.now();
    if (sekarang > akun.langkahTerakhir && sisaMs > 3_000) {
      akun.langkahTerakhir = sekarang;
      return totp(akun.totpKunci, sekarang);
    }
    await new Promise((r) => setTimeout(r, sisaMs + 500));
  }
}

async function kirimFormulir(page: Page, idForm: string): Promise<void> {
  await page.locator(`#${idForm}`).locator('input[type="submit"], button[type="submit"]').first().click();
}

/** Keycloak membatasi laju kiriman formulir yang terlalu rapat (pola JEDA di keycloak_check.py). */
const jedaKirim = (): Promise<void> => new Promise((r) => setTimeout(r, 1_200));

const PILIH_FAKTOR =
  "#kc-totp-settings-form, #kc-otp-login-form, #kc-rs-wa-otp-form, #kc-rs-wa-kirim-form, #kc-rs-wa-enroll-form";

/** Halaman faktor kedua yang sedang tampil (TOTP realm admin, kode WhatsApp atau pendaftaran nomor realm korporat). */
export function halamanFaktorKedua(page: Page): ReturnType<Page["locator"]> {
  return page.locator(PILIH_FAKTOR).first();
}

/**
 * Ketik kode WhatsApp ke isian kode di formulir `form` seperti pengguna: isian dicari lewat labelnya (satu label untuk
 * seluruh kode), lalu diketik per karakter. Di tema korporat isian ini lapisan transparan di atas kotak per karakter
 * (rs-kode.ftl, js/rsKodeKotak.js); nilai yang dikirim tetap satu isian `otp` (kontrak provider rs-wa-otp).
 */
export async function ketikKodeWa(form: Locator, kode = E2E.kodeWa()): Promise<void> {
  const isian = form.getByRole("textbox", { name: "Kode dari WhatsApp" });
  await expect(isian).toHaveAttribute("name", "otp");
  await isian.click();
  await isian.pressSequentially(kode);
  await expect(isian).toHaveValue(kode.toUpperCase());
}

/** Isi kode WhatsApp di layar `rs-wa-otp-form` (login HR, US-1904 AC1 sesudah A32-T6). */
export async function isiKodeWa(page: Page): Promise<void> {
  const form = page.locator("#kc-rs-wa-otp-form");
  await expect(form).toBeVisible();
  await ketikKodeWa(form);
  await jedaKirim();
  await page.locator("#kc-rs-wa-otp-form #kc-login").click();
}

/**
 * Verifikasi WhatsApp mode reverse (ADR-037, CR-062; `E2E_WA_MODE=reverse`): pengguna tidak mengetik kode. Stack E2E
 * tidak terhubung ke WhatsApp, jadi pesan dikirim lewat panel simulator otp-relay dari nomor `nomor` (teks pesan yang
 * benar disusun provider dari catatan sesi; `teksLain` hanya untuk uji negatif). Kode tidak pernah dibaca test.
 */
export async function kirimLewatSimulator(page: Page, nomor: string, teksLain = ""): Promise<void> {
  const panel = page.locator("#kc-rs-wa-simulator");
  await expect(panel).toBeVisible();
  await panel.locator('input[name="sim_sender"]').fill(nomor);
  await panel.locator('textarea[name="sim_text"]').fill(teksLain);
  await jedaKirim();
  await panel.locator("#kc-rs-wa-simulate").click();
}

/**
 * Satu langkah required action `rs-wa-enroll` (ADR-032 butir 6): isi nomor, isi kode, lalu terima tawaran kode
 * pemulihan (dibuat agar US-1904 AC7 dapat diuji). Langkah `confirm` (nomor terisi) hanya untuk akun yang nomornya
 * diisi di formulir daftar (`akun.nomorWa` sudah ada, pasien CR-048 B48-T5): kode dikirim ke nomor itu. Langkah
 * `password` (mode pemulihan) tidak terjadi di aktivasi pertama; bila muncul, test gagal supaya penyimpangan alur
 * terlihat.
 */
export async function langkahDaftarWa(page: Page, akun: Akun): Promise<void> {
  const form = page.locator("#kc-rs-wa-enroll-form");
  await expect(form).toBeVisible();
  const langkah = (await form.getAttribute("data-rs-wa-step")) ?? "";
  await jedaKirim();
  if (langkah === "confirm") {
    // Nomor sudah terisi dari formulir daftar (pasien, CR-048 B48-T5: atribut `rs_wa_phone_pending`). Layar hanya
    // menampilkan empat digit terakhir; nomor itu yang dikirimi kode, bukan nomor baru.
    if (akun.nomorWa === null) throw new Error("langkah confirm tanpa nomor dari formulir daftar");
    await expect(page.locator("#kc-rs-wa-bantuan")).toContainText(akun.nomorWa.slice(-4));
    await page.locator("#kc-rs-wa-send").click();
  } else if (langkah === "input") {
    akun.nomorWa = nomorSintetis();
    await page.locator('#kc-rs-wa-enroll-form input[name="phone"]').fill(akun.nomorWa);
    await page.locator("#kc-rs-wa-send").click();
  } else if (langkah === "code") {
    await ketikKodeWa(form);
    await page.locator("#kc-rs-wa-verify").click();
  } else if (langkah === "offer") {
    await page.locator("#kc-rs-wa-codes").click();
  } else {
    throw new Error(`langkah pendaftaran nomor WhatsApp tak terduga saat aktivasi: ${langkah}`);
  }
  // Halaman berikut sudah dimuat bila langkah ini tidak lagi tampil (kode salah atau nomor ditolak = langkah sama
  // dirender ulang dengan galat, sehingga test gagal di sini dengan jelas).
  await expect(page.locator(`#kc-rs-wa-enroll-form[data-rs-wa-step="${langkah}"]`)).toHaveCount(0);
  await page.waitForLoadState("load");
}

/**
 * Faktor kedua sesudah password: realm `admin` mendaftarkan TOTP (Configure OTP) beserta kode pemulihan atau mengisi
 * kode TOTP; realm `korporat` mengisi kode WhatsApp. Berhenti setelah halaman faktor kedua terlewati.
 */
export async function selesaikanMfa(page: Page, akun: Akun): Promise<void> {
  const daftar = page.locator("#kc-totp-settings-form");
  const isian = page.locator("#kc-otp-login-form");
  const wa = page.locator("#kc-rs-wa-otp-form");
  const kirim = page.locator("#kc-rs-wa-kirim-form");
  await expect(halamanFaktorKedua(page)).toBeVisible();
  if (await kirim.isVisible()) {
    if (akun.nomorWa === null) throw new Error("akun tanpa nomor WhatsApp untuk mode reverse");
    await kirimLewatSimulator(page, akun.nomorWa);
    await expect(kirim).toBeHidden();
    return;
  }
  if (await wa.isVisible()) {
    await isiKodeWa(page);
    await expect(wa).toBeHidden();
    return;
  }
  if (await daftar.isVisible()) {
    akun.totpKunci = await page.locator('#kc-totp-settings-form input[name="totpSecret"]').inputValue();
    await page.locator('#kc-totp-settings-form input[name="totp"]').fill(await kodeBaru(akun));
    const label = page.locator('#kc-totp-settings-form input[name="userLabel"]');
    if ((await label.count()) > 0) await label.fill("e2e");
    await kirimFormulir(page, "kc-totp-settings-form");
    const kode = page.locator("#kc-recovery-codes-settings-form");
    await expect(daftar).toBeHidden();
    if (await kode.isVisible().catch(() => false)) {
      await simpanKodePemulihan(page, akun);
    }
    return;
  }
  await page.locator('#kc-otp-login-form input[name="otp"]').fill(await kodeBaru(akun));
  await kirimFormulir(page, "kc-otp-login-form");
  await expect(isian).toBeHidden();
}

/** Halaman kode pemulihan (sekali tampil): catat kodenya, centang konfirmasi, lanjut. */
export async function simpanKodePemulihan(page: Page, akun: Akun): Promise<void> {
  await expect(page.locator("#kc-recovery-codes-list li").first()).toBeVisible();
  // Nilai mentah (tanpa tanda hubung tampilan) dari isian tersembunyi formulir yang sama.
  const mentah = await page.locator('#kc-recovery-codes-settings-form input[name="generatedRecoveryAuthnCodes"]').inputValue();
  akun.kodePemulihan = mentah
    .split(",")
    .map((k) => k.trim())
    .filter((k) => k !== "");
  expect(akun.kodePemulihan.length).toBeGreaterThan(0);
  await page.locator("#kcRecoveryCodesConfirmationCheck").check();
  await kirimFormulir(page, "kc-recovery-codes-settings-form");
  await expect(page.locator("#kc-recovery-codes-settings-form")).toBeHidden();
}

/**
 * Masuk memakai kode pemulihan (US-1904 AC7 porsi Fase 1): sesudah password realm `korporat` layar kode WhatsApp selalu
 * tampil lebih dulu (TD-204); "Coba cara lain" lalu pilih kode pemulihan, kirim kode. Kode yang dipakai dikeluarkan
 * dari daftar akun; pemanggil memeriksa hasilnya.
 */
export async function masukDenganKodePemulihan(page: Page, akun: Akun, kode: string, idEksekusiKode: string): Promise<void> {
  await expect(page.locator("#kc-rs-wa-otp-form")).toBeVisible();
  await jedaKirim();
  await page.locator("#try-another-way").click();
  const isian = page.locator("#kc-recovery-code-login-form");
  const pilihan = page.locator(`[name="authenticationExecution"][value="${idEksekusiKode}"]`);
  await pilihan.or(isian).first().waitFor({ state: "attached" });
  if ((await isian.count()) === 0) {
    // Pilihan "kode pemulihan" di halaman pilih cara masuk: tombol bernilai eksekusi, atau isian tersembunyi di
    // formulirnya sendiri (kc-select-credential-form); keduanya sama dengan memilih kartu itu.
    await pilihan.first().evaluate((el) => {
      if (el instanceof HTMLButtonElement) el.click();
      else (el as HTMLInputElement).form?.requestSubmit();
    });
  }
  await expect(isian).toBeVisible();
  await page.locator('#kc-recovery-code-login-form input[name="recoveryCodeInput"]').fill(kode);
  await jedaKirim();
  await kirimFormulir(page, "kc-recovery-code-login-form");
  akun.kodePemulihan = akun.kodePemulihan.filter((k) => k !== kode);
}

/**
 * Login ulang paksa `max_age=0` dengan sesi SSO Keycloak yang masih aktif (A32-T15 P10; KEPUTUSAN-910, KEPUTUSAN-1040;
 * pola `kirim_password_ulang` keycloak_check.py): cookie SSO tidak cukup, halaman password realm `korporat` tampil
 * (nama pengguna sudah ditetapkan Keycloak; isian email hanya diisi bila tetap dirender), lalu halaman kode WhatsApp.
 * Gagal bila salah satu halaman tidak tampil.
 */
export async function masukUlang(page: Page, akun: Akun): Promise<void> {
  await expect(page.locator("#kc-form-login #password")).toBeVisible();
  const nama = page.locator("#kc-form-login #username");
  if (await nama.isVisible()) await nama.fill(akun.email);
  await page.locator("#kc-form-login #password").fill(akun.password);
  await jedaKirim();
  await page.locator("#kc-login").click();
  await isiKodeWa(page);
  await expect(page.locator("#kc-rs-wa-otp-form")).toBeHidden();
}
