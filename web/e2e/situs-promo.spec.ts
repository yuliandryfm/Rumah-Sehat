// Tempat tayang promo kanal situs (CR-058, KEPUTUSAN-1702 opsi A) di peramban sungguhan: Admin Konten menayangkan
// promo dari Back Office, situs menampilkannya di bagian Promo Beranda, halaman /promo, dan detailnya; promo draf dan
// promo kanal aplikasi saja tidak tampil; promo yang dihapus kembali 404 dan hilang dari Beranda. TD-668: form promo
// tanpa isian halaman situs (Q2) dan "Berlaku sampai" dari selesai tayang CMS di kartu dan detail (Q1).
//
// Pakai: bash scripts/e2e-korporat.sh situs-promo.spec.ts
//
// Data sintetis saja.

import { expect, test, type Browser, type Page } from "@playwright/test";
import { masuk } from "./lib/alur.ts";
import { buatAdmin } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";

const kode = (): string => String(Math.floor(100_000 + Math.random() * 900_000));

async function konteks(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  return await k.newPage();
}

/** Membuat draf promo lewat editor Back Office; mengembalikan ID konten dari URL editor. */
async function buatPromo(bo: Page, judul: string, kanal: "Situs" | "Aplikasi", isi: string): Promise<string> {
  await bo.goto(`${E2E.backoffice()}/konten/baru`);
  await bo.getByLabel("Judul").fill(judul);
  await bo.getByLabel("Jenis").selectOption({ label: "Promo" });
  await bo.getByLabel("Kanal").selectOption({ label: kanal });
  // TD-668 Q2: promo tidak memilih halaman situs tujuan.
  await expect(bo.getByLabel("Halaman situs tujuan")).toHaveCount(0);
  await bo.getByLabel("Isi (Markdown)").fill(isi);
  await bo.getByRole("button", { name: "Simpan draf" }).click();
  await bo.waitForURL(/\/konten\/[0-9a-f-]{36}$/);
  return bo.url().split("/").pop() ?? "";
}

async function tayangkan(bo: Page, selesai?: string): Promise<void> {
  if (selesai !== undefined) await bo.getByLabel("Selesai tayang").fill(selesai);
  await bo.getByRole("button", { name: "Tayangkan" }).click();
  await bo.getByRole("alertdialog").getByRole("button", { name: "Tayangkan" }).click();
  await expect(bo.getByText("Konten ditayangkan.")).toBeVisible();
}

test("SP-1: promo kanal situs tampil di Beranda, /promo, dan detail; draf, kanal aplikasi, dan terhapus tidak (CR-058, US-1801 AC3, AC5, US-1802 AC1, AC3)", async ({ browser }) => {
  const admin = await buatAdmin("konten-promo", ["content"]);
  const bo = await konteks(browser);
  await masuk(bo, E2E.backoffice(), admin.akun);

  const n = kode();
  const judulTayang = `Promo situs sintetis ${n}`;
  const judulDraf = `Promo draf sintetis ${n}`;
  const judulAplikasi = `Promo aplikasi sintetis ${n}`;
  const isi = `Informasi promo **sintetis** untuk uji ${n}.\n\n- Berlaku selama periode tayang.\n- Lihat [halaman layanan](/layanan).`;

  const idDraf = await buatPromo(bo, judulDraf, "Situs", isi);
  const idAplikasi = await buatPromo(bo, judulAplikasi, "Aplikasi", isi);
  await tayangkan(bo);
  const idTayang = await buatPromo(bo, judulTayang, "Situs", isi);
  // Selesai tayang 30 Juni 2030 23.59 WIB (isian datetime-local Back Office dalam WIB).
  await tayangkan(bo, "2030-06-30T23:59");
  const berlaku = "Berlaku sampai 30 Juni 2030";

  const situs = await konteks(browser);
  // Butir 1: bagian Promo di Beranda memuat promo tayang (paling banyak tiga kartu), tanpa cookie.
  const beranda = await situs.goto(`${E2E.situs()}/`);
  expect(beranda?.status()).toBe(200);
  expect(beranda?.headers()["set-cookie"]).toBeUndefined();
  const bagian = situs.getByRole("region", { name: "Promo yang sedang berlangsung" });
  await expect(bagian.getByRole("link", { name: judulTayang })).toHaveAttribute("href", `/promo/${idTayang}`);
  await expect(bagian.locator(".situs-promo", { hasText: judulTayang }).locator(".situs-promo__berlaku")).toHaveText(berlaku);
  expect(await bagian.locator(".situs-promo").count()).toBeLessThanOrEqual(3);
  await expect(bagian.getByText(judulDraf)).toHaveCount(0);
  await expect(bagian.getByText(judulAplikasi)).toHaveCount(0);

  // Butir 4: menu Promo di navigasi utama menuju /promo. Butir 2: daftar memuat promo tayang saja.
  await situs.getByRole("navigation", { name: "Utama" }).getByRole("link", { name: "Promo" }).click();
  await situs.waitForURL(`${E2E.situs()}/promo`);
  await expect(situs.getByRole("heading", { level: 1, name: "Promo" })).toBeVisible();
  await expect(situs.getByRole("link", { name: judulTayang })).toBeVisible();
  await expect(situs.locator(".situs-promo", { hasText: judulTayang }).locator(".situs-promo__berlaku")).toHaveText(berlaku);
  await expect(situs.getByText(judulDraf)).toHaveCount(0);
  await expect(situs.getByText(judulAplikasi)).toHaveCount(0);

  // Butir 3: detail merender Markdown aman lewat renderer bersama, dengan catatan hanya informasi; tanpa harga.
  await situs.getByRole("link", { name: judulTayang }).click();
  await situs.waitForURL(`${E2E.situs()}/promo/${idTayang}`);
  await expect(situs.getByRole("heading", { level: 1, name: judulTayang })).toBeVisible();
  await expect(situs.locator(".situs-halhero .situs-promo__berlaku")).toHaveText(berlaku);
  await expect(situs.locator(".situs-md strong")).toHaveText("sintetis");
  await expect(situs.getByRole("link", { name: "halaman layanan" })).toHaveAttribute("href", "/layanan");
  await expect(situs.getByRole("note")).toHaveText(
    "Promo ini berupa informasi. Harga layanan tetap mengikuti yang tampil di aplikasi Ruang Sehat saat pemesanan.",
  );
  expect(await situs.locator("main").innerText()).not.toMatch(/Rp\s?\d|\d+\s?%|voucher|diskon/i);
  expect(await situs.context().cookies()).toEqual([]);

  // Draf, kanal aplikasi saja, ID bukan UUID: halaman tidak ditemukan.
  for (const jalur of [`/promo/${idDraf}`, `/promo/${idAplikasi}`, "/promo/bukan-uuid"]) {
    expect((await situs.goto(`${E2E.situs()}${jalur}`))?.status(), jalur).toBe(404);
  }

  // Promo tayang dihapus (dengan alasan): detail kembali 404 dan hilang dari daftar dan Beranda.
  await bo.goto(`${E2E.backoffice()}/konten/${idTayang}`);
  await bo.getByRole("button", { name: "Hapus" }).click();
  const dialog = bo.getByRole("alertdialog");
  await dialog.getByRole("textbox").fill("Uji E2E: promo sintetis ditarik dari situs.");
  await dialog.getByRole("button", { name: "Hapus" }).click();
  await bo.waitForURL(`${E2E.backoffice()}/konten`);
  expect((await situs.goto(`${E2E.situs()}/promo/${idTayang}`))?.status()).toBe(404);
  await situs.goto(`${E2E.situs()}/promo`);
  await expect(situs.getByText(judulTayang)).toHaveCount(0);
  await situs.goto(`${E2E.situs()}/`);
  await expect(situs.getByText(judulTayang)).toHaveCount(0);
});
