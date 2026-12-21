// Langkah alur yang dipakai beberapa skenario E2E (KHUSUS E2E): masuk lewat Keycloak, aktivasi dari email, pendaftaran
// perusahaan, unggah dokumen. Faktor kedua selalu lewat lib/mfa.ts (TD-189).

import { deflateSync } from "node:zlib";
import { expect, type Page } from "@playwright/test";
import { E2E } from "./lingkungan.ts";
import { tautanAksi, tungguEmail } from "./email.ts";
import { emailAcak } from "./fixture.ts";
import { langkahDaftarWa, selesaikanMfa, simpanKodePemulihan, type Akun } from "./mfa.ts";

/** Keycloak membatasi laju kiriman formulir yang terlalu rapat (pola JEDA di keycloak_check.py). */
export const jeda = (ms = 1_200): Promise<void> => new Promise((r) => setTimeout(r, ms));

/** Isi formulir login Keycloak (tema korporat atau tema admin; id isian sama). */
export async function isiLoginKeycloak(page: Page, akun: Akun): Promise<void> {
  await expect(page.locator("#kc-form-login")).toBeVisible();
  await page.locator("#username").fill(akun.email);
  await page.locator("#password").fill(akun.password);
  await jeda();
  await page.locator("#kc-login").click();
}

/** Masuk ke aplikasi BFF (`asal`) dari awal: `/auth/login` → Keycloak → faktor kedua → kembali ke aplikasi. */
export async function masuk(page: Page, asal: string, akun: Akun): Promise<void> {
  await page.goto(`${asal}/auth/login`);
  await isiLoginKeycloak(page, akun);
  await selesaikanMfa(page, akun);
  await page.waitForURL((u) => u.origin === new URL(asal).origin, { timeout: 30_000 });
}

/**
 * Aktivasi akun HR dari email (US-1901 AC1 verifikasi email, US-1904 AC1 porsi Fase 1; undangan HR lain US-1904
 * AC2. Bukan US-1903, perusahaan buatan Verifikator, yang tidak diuji E2E, lihat TD-191): buka tautan token aksi lalu
 * selesaikan required action yang muncul (verifikasi email, atur password, daftarkan nomor WhatsApp `rs-wa-enroll`
 * dengan kode dari otp-relay, buat dan simpan kode pemulihan; KEPUTUSAN-843) sampai Keycloak tidak meminta apa pun lagi.
 */
export async function aktivasiDariEmail(page: Page, akun: Akun, sudah: Set<string>): Promise<void> {
  const email = await tungguEmail(akun.email, sudah);
  sudah.add(email.berkas);
  await page.goto(tautanAksi(email));
  for (let i = 0; i < 12; i++) {
    await page.waitForLoadState("load");
    const lanjut = page.locator('a[href*="action-token"]');
    if (await page.locator("#kc-passwd-update-form").isVisible()) {
      await page.locator("#password-new").fill(akun.password);
      await page.locator("#password-confirm").fill(akun.password);
      await jeda();
      await page.locator("#kc-passwd-update-form").locator('[type="submit"]').first().click();
    } else if (await page.locator("#kc-rs-wa-enroll-form").isVisible()) {
      await langkahDaftarWa(page, akun);
    } else if (await page.locator("#kc-totp-settings-form, #kc-otp-login-form, #kc-rs-wa-otp-form, #kc-rs-wa-kirim-form").first().isVisible()) {
      // #kc-rs-wa-kirim-form: pendaftaran nomor mode reverse (E2E_WA_MODE=reverse, TD-771), pesan dari akun.nomorWa.
      await jeda();
      await selesaikanMfa(page, akun);
    } else if (await page.locator("#kc-recovery-codes-settings-form").isVisible()) {
      await jeda();
      await simpanKodePemulihan(page, akun);
    } else if ((await lanjut.count()) > 0) {
      await jeda();
      await lanjut.first().click();
    } else {
      return;
    }
  }
  throw new Error("aktivasi tidak selesai dalam 12 halaman Keycloak");
}

export interface DataPerusahaan {
  readonly namaBadan: string;
  readonly nib: string;
  readonly npwp: string;
  readonly alamat: string;
  readonly telepon: string;
  readonly namaHr: string;
  readonly jabatan: string;
  readonly emailHr: string;
}

/** Angka acak `n` digit (NIB/NPWP sintetis; tidak dicek ke OSS/DJP di Fase 1). */
export function angka(n: number): string {
  let s = String(1 + Math.floor(Math.random() * 9));
  while (s.length < n) s += String(Math.floor(Math.random() * 10));
  return s;
}

/** Data perusahaan sintetis acak (domain `uji.invalid`, NIB/NPWP acak); `huruf` membedakan perusahaan di satu run. */
export function dataPerusahaan(huruf: string): DataPerusahaan {
  return {
    namaBadan: `PT Uji Sintetis ${huruf} ${angka(4)}`,
    nib: angka(13),
    npwp: angka(16),
    // Blok acak 4 digit: nomor 2 digit sempat bertabrakan antar-perusahaan dan menggagalkan uji isolasi PR-3 (TD-891).
    alamat: `Jl. Contoh Sintetis No. ${angka(2)} Blok ${angka(4)}, Jakarta`,
    telepon: `021${angka(8)}`,
    namaHr: `HR Sintetis ${huruf}`,
    jabatan: "Manajer HR",
    emailHr: emailAcak(`hr-${huruf.toLowerCase()}`),
  };
}

/** Formulir `/daftar` tiga langkah (US-1901 AC1): data perusahaan, data HR, persetujuan dan kirim. */
export async function daftarPerusahaan(page: Page, d: DataPerusahaan): Promise<void> {
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  await page.getByLabel("Nama badan usaha").fill(d.namaBadan);
  await page.getByLabel("NIB", { exact: true }).fill(d.nib);
  await page.getByLabel("NPWP perusahaan").fill(d.npwp);
  await page.getByLabel("Alamat kantor").fill(d.alamat);
  await page.getByLabel("Telepon kantor").fill(d.telepon);
  await page.getByRole("button", { name: "Lanjut" }).click();
  await page.getByLabel("Nama lengkap").fill(d.namaHr);
  await page.getByLabel("Jabatan").fill(d.jabatan);
  await page.getByLabel("Email kerja").fill(d.emailHr);
  await page.getByRole("button", { name: "Lanjut" }).click();
  // Ringkasan dan teks persetujuan versi terbit; centang semua butir wajib.
  await expect(page.getByRole("region", { name: "Teks persetujuan" })).toBeVisible();
  for (const kotak of await page.getByRole("checkbox", { name: /\(wajib\)$/ }).all()) await kotak.check();
  await page.getByRole("button", { name: "Kirim pendaftaran" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Periksa email Anda" })).toBeVisible();
}

function crc32(buf: Buffer): number {
  let c = ~0;
  for (const b of buf) {
    c ^= b;
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return ~c >>> 0;
}

/** PNG sintetis yang sah (8x8 piksel abu-abu, warna per dokumen agar isinya berbeda). */
export function pngSintetis(nilai: number): Buffer {
  const potongan = (jenis: string, isi: Buffer): Buffer => {
    const len = Buffer.alloc(4);
    len.writeUInt32BE(isi.length);
    const ji = Buffer.concat([Buffer.from(jenis, "ascii"), isi]);
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(ji));
    return Buffer.concat([len, ji, crc]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(8, 0);
  ihdr.writeUInt32BE(8, 4);
  ihdr[8] = 8; // kedalaman bit
  ihdr[9] = 0; // grayscale
  const baris = Buffer.concat(Array.from({ length: 8 }, () => Buffer.from([0, ...Array<number>(8).fill(nilai & 0xff)])));
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    potongan("IHDR", ihdr),
    potongan("IDAT", deflateSync(baris)),
    potongan("IEND", Buffer.alloc(0)),
  ]);
}

export const LABEL_DOKUMEN = ["Dokumen NIB", "Dokumen NPWP", "Bukti kewenangan pendaftar"] as const;

/** Unggah atau ganti satu dokumen di `/verifikasi` (US-1901 AC6) lewat slot bertanda tangan. */
export async function unggahDokumen(page: Page, label: string, nilai: number): Promise<void> {
  const grup = page.getByRole("group", { name: label, exact: true });
  await grup.locator('input[type="file"]').setInputFiles({
    name: `${label.toLowerCase().replace(/\s+/g, "-")}.png`,
    mimeType: "image/png",
    buffer: pngSintetis(nilai),
  });
  await grup.getByRole("button", { name: /^(Unggah|Ganti dokumen)$/ }).click();
  // Pesan status per unggahan (lencana "Terunggah" sudah tampil sebelum penggantian, jadi tidak cukup).
  await expect(page.getByRole("status").filter({ hasText: `${label} berhasil diunggah.` })).toBeVisible({ timeout: 30_000 });
  await expect(grup.getByText("Terunggah", { exact: true })).toBeVisible();
}

/**
 * Login pertama HR sesudah aktivasi (TD-192, TD-211, TD-196): akun baru aktif setelah pengambil event Keycloak membaca
 * LOGIN pertama, jadi panggilan API pertama dapat dijawab 401 `2007` dan web korporat menampilkan layar "Aktivasi akun
 * belum selesai" dengan tombol "Coba lagi" (BFF mempertahankan sesi, KEPUTUSAN-855). Test menekan "Coba lagi" seperti
 * pengguna, paling lama `batasMs`, dan mengembalikan berapa kali layar itu tampil (dicatat sebagai anotasi test).
 */
export async function masukPertama(page: Page, asal: string, akun: Akun, batasMs = 120_000): Promise<number> {
  await masuk(page, asal, akun);
  // `/verifikasi` menampilkan lencana status (perusahaan belum aktif) atau "Perusahaan Anda sudah terverifikasi"
  // (aktif) hanya sesudah jawaban API, jadi keadaan akhir halaman tidak tertukar dengan judul yang tampil sebelum API
  // menjawab.
  await page.goto(`${asal}/verifikasi`);
  const layarTunggu = page.getByRole("heading", { level: 1, name: "Aktivasi akun belum selesai" });
  const lencana = page.locator(".kp-baris-status").or(page.getByText("Perusahaan Anda sudah terverifikasi", { exact: true }));
  const akhir = Date.now() + batasMs;
  let tampil = 0;
  for (;;) {
    await expect(lencana.or(layarTunggu).first()).toBeVisible();
    if (!(await layarTunggu.isVisible())) return tampil;
    tampil += 1;
    if (Date.now() > akhir) throw new Error(`akun HR belum aktif ${String(batasMs / 1000)} detik sesudah login pertama`);
    await jeda(2_000);
    await page.getByRole("button", { name: "Coba lagi" }).click();
    await page.waitForLoadState("load");
  }
}

/** Status perusahaan di `/verifikasi` sebagai teks lencana. */
export async function statusVerifikasi(page: Page): Promise<string> {
  await page.goto(`${E2E.korporat()}/verifikasi`);
  const lencana = page.locator(".kp-baris-status").first();
  await expect(lencana).toBeVisible();
  return (await lencana.innerText()).trim();
}
