// Pengelolaan konten (CMS) Back Office di peramban sungguhan, penutup US-1101: artikel berkategori dan bergambar dari
// draf sampai tampil di situs (AC1), jadwal tayang mendatang dan arsip (AC2; sebelumnya hanya test Rust, TD-191),
// hapus dengan alasan dan pulihkan beserta audit E-16 (AC3), dan akun tanpa aplikasi Situs Ruang Sehat ditolak
// (CR-063). AC4 (promo hanya informasi) diuji `content_cms.rs::site_promo_is_information_only_and_never_changes_prices`
// dan e2e `situs-promo.spec.ts`.
//
// Pakai: bash scripts/e2e-korporat.sh backoffice-konten.spec.ts
//        E2E_CUPLIKAN=/jalur/absolut bash scripts/e2e-korporat.sh backoffice-konten.spec.ts  (cuplikan desktop + 390 px)
//
// Data sintetis saja.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { angka, jeda, masuk, pngSintetis } from "./lib/alur.ts";
import { sqlAudit, tungguRelayAudit } from "./lib/audit.ts";
import { bff, rc } from "./lib/bff.ts";
import { buatAdmin, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { RC } from "../packages/api-client/src/amplop.ts";

test.describe.configure({ mode: "serial" });

const DIR = process.env["E2E_CUPLIKAN"] ?? "";
const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

const konteks: BrowserContext[] = [];
let admin: { akun: Parameters<typeof masuk>[2]; accountId: string };
let bo: Page;

/**
 * Konteks peramban baru. `bypassCSP` hanya untuk konteks Back Office yang mengunggah gambar: object storage uji berupa
 * http, sedangkan CSP build produksi hanya mengizinkan origin unggah https (KEPUTUSAN-821, KEPUTUSAN-1903, TD-190).
 */
async function halamanBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  konteks.push(k);
  return k.newPage();
}

async function cuplik(p: Page, nama: string): Promise<void> {
  if (DIR === "") return;
  const semula = p.viewportSize() ?? { width: 1440, height: 900 };
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await p.evaluate(() => document.fonts.ready);
    await jeda(500);
    await p.screenshot({ path: `${DIR}/us1101-${nama}-${l.label}.png`, fullPage: true });
  }
  await p.setViewportSize(semula);
}

/** Membuka daftar konten lewat aplikasi Situs Ruang Sehat (CR-063, KEPUTUSAN-1922). */
async function bukaDaftar(p: Page): Promise<void> {
  await p.goto(`${E2E.backoffice()}/aplikasi/situs`);
  await p.getByRole("navigation", { name: "Menu" }).getByRole("link", { name: "Konten" }).click();
  await expect(p.getByRole("heading", { level: 1, name: "Daftar konten" })).toBeVisible();
  await expect(p.getByLabel("Memuat daftar konten")).toHaveCount(0);
}

/** Draf artikel baru dari editor; mengembalikan ID konten dari URL editor. */
async function buatArtikel(p: Page, judul: string, isi: string, kategori: string): Promise<string> {
  await bukaDaftar(p);
  await p.getByRole("link", { name: "Buat konten" }).click();
  await expect(p.getByRole("heading", { level: 1, name: "Buat konten" })).toBeVisible();
  await p.getByLabel("Judul").fill(judul);
  await p.getByLabel("Jenis").selectOption({ label: "Artikel" });
  await p.getByLabel("Kanal").selectOption({ label: "Aplikasi dan situs" });
  await p.getByLabel("Halaman situs tujuan").selectOption({ label: "Artikel/berita" });
  await p.getByLabel("Kategori (opsional)").fill(kategori);
  await p.getByLabel("Isi (Markdown)").fill(isi);
  await p.getByRole("button", { name: "Simpan draf" }).click();
  await p.waitForURL(/\/konten\/[0-9a-f-]{36}$/);
  return p.url().split("/").pop() ?? "";
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  // Admin Konten yang hanya memegang aplikasi Situs Ruang Sehat (CR-063).
  admin = await buatAdmin("konten-cms", ["content"], ["public_site"]);
  bo = await halamanBaru(browser, true);
  await masuk(bo, E2E.backoffice(), admin.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

// trace: US-1101 AC1, US-1802 AC1, AC5
test("KN-1: artikel berkategori dan bergambar disimpan sebagai Draf dengan pratinjau, lalu tayang di situs dengan kategori dan gambarnya (US-1101 AC1)", async ({ browser }) => {
  const n = angka(6);
  const judul = `Menjaga pola makan keluarga ${n}`;
  const kategori = `Gizi keluarga ${n}`;
  const isi = `## Sarapan bergizi\n\nSarapan membantu anak tetap fokus di sekolah. Kode uji ${n}.`;
  const id = await buatArtikel(bo, judul, isi, kategori);

  // Draf dan pratinjau (AC1): status Draf, isian kategori termuat ulang, pratinjau merender isi.
  await expect(bo.getByRole("heading", { level: 1, name: `Ubah konten: ${judul}` })).toBeVisible();
  await expect(bo.getByText("Draf", { exact: true }).first()).toBeVisible();
  await expect(bo.getByLabel("Kategori (opsional)")).toHaveValue(kategori);
  const pratinjau = bo.frameLocator('iframe[title="Pratinjau konten"]');
  await expect(pratinjau.getByRole("heading", { level: 2, name: "Sarapan bergizi" })).toBeVisible();

  // Draf belum tampil di situs.
  const situs = await halamanBaru(browser);
  expect((await situs.goto(`${E2E.situs()}/artikel/${id}`))?.status()).toBe(404);

  // Gambar: teks alternatif wajib sebelum unggah (negatif), lalu unggah lewat FileInput (KEPUTUSAN-1920).
  await bo.getByLabel(/Berkas gambar/).setInputFiles({ name: "sarapan.png", mimeType: "image/png", buffer: pngSintetis(90) });
  await expect(bo.getByText("sarapan.png")).toBeVisible();
  await bo.getByRole("button", { name: "Unggah dan pasang gambar" }).click();
  await expect(bo.getByText(/Teks alternatif wajib diisi sebelum gambar dipasang/)).toBeVisible();
  await bo.getByLabel("Teks alternatif gambar").fill("Piring berisi nasi, sayur, dan buah");
  await bo.getByRole("button", { name: "Unggah dan pasang gambar" }).click();
  await expect(bo.getByText("Gambar dipasang.")).toBeVisible();
  const ket = bo.locator(".bo-gambar-terpasang");
  await expect(ket).toContainText('Gambar terpasang dengan teks alternatif "Piring berisi nasi, sayur, dan buah"');
  // Tanpa ID berkas mentah di layar.
  const fileId = sql(E2E.dbSuperuser(), "SELECT image_file_id::text FROM app.cms_content WHERE id = :'id'", { id });
  expect(fileId).toMatch(/^[0-9a-f-]{36}$/);
  expect(await bo.locator("main").innerText()).not.toContain(fileId);
  // Pratinjau tetap merender isi setelah gambar dipasang (gambar draf tidak dimuat, KEPUTUSAN-1701).
  await expect(pratinjau.getByRole("heading", { level: 2, name: "Sarapan bergizi" })).toBeVisible();
  await cuplik(bo, "kn1-draf-bergambar");

  await bo.getByRole("button", { name: "Tayangkan" }).click();
  await bo.getByRole("alertdialog").getByRole("button", { name: "Tayangkan" }).click();
  await expect(bo.getByText("Konten ditayangkan.")).toBeVisible();
  await expect(bo.getByLabel("Kategori (opsional)")).toBeDisabled();

  // Situs: detail menampilkan chip kategori dan gambar bertekstual alternatif dari endpoint gambar publik.
  expect((await situs.goto(`${E2E.situs()}/artikel/${id}`))?.status()).toBe(200);
  await expect(situs.getByRole("heading", { level: 1, name: judul })).toBeVisible();
  await expect(situs.locator(".situs-chip", { hasText: kategori })).toBeVisible();
  const img = situs.getByRole("img", { name: "Piring berisi nasi, sayur, dan buah" });
  await expect(img).toHaveAttribute("src", /\/v1\/public\/content\/images\/[0-9a-f-]{36}$/);
  const src = (await img.getAttribute("src")) ?? "";
  const gambar = await situs.request.get(new URL(new URL(src, E2E.situs()).pathname, E2E.api()).href);
  expect(gambar.status()).toBe(200);
  expect(gambar.headers()["content-type"]).toBe("image/png");
  await cuplik(situs, "kn1-situs-detail");
  // Daftar artikel situs memuat kartu dengan chip kategori.
  await situs.goto(`${E2E.situs()}/artikel`);
  await expect(situs.locator(".situs-artikel", { hasText: judul }).locator(".situs-chip")).toHaveText(kategori);
});

// trace: US-1101 AC2
test("KN-2: jadwal tayang mendatang = Tayang (terjadwal) dan belum tampil di situs; diarsipkan tidak tampil (US-1101 AC2)", async ({ browser }) => {
  const n = angka(6);
  const judul = `Artikel terjadwal sintetis ${n}`;
  const id = await buatArtikel(bo, judul, `Isi artikel terjadwal ${n}.`, "Edukasi");
  await bo.getByLabel("Mulai tayang").fill("2030-06-30T08:00");
  await bo.getByRole("button", { name: "Jadwalkan" }).click();
  await bo.getByRole("alertdialog").getByRole("button", { name: "Jadwalkan" }).click();
  await expect(bo.getByText("Konten dijadwalkan.")).toBeVisible();

  const situs = await halamanBaru(browser);
  expect((await situs.goto(`${E2E.situs()}/artikel/${id}`))?.status()).toBe(404);

  await bukaDaftar(bo);
  const baris = bo.getByRole("row", { name: new RegExp(judul) });
  await expect(baris.getByText("Tayang (terjadwal)")).toBeVisible();
  await expect(baris).toContainText("30 Jun 2030");
  await cuplik(bo, "kn2-daftar-terjadwal");

  await baris.getByRole("link", { name: "Lihat" }).click();
  await bo.getByRole("button", { name: "Arsipkan" }).click();
  await expect(bo.getByText("Konten diarsipkan dan tidak tampil lagi.")).toBeVisible();
  await bukaDaftar(bo);
  await expect(bo.getByRole("row", { name: new RegExp(judul) }).getByText("Diarsipkan")).toBeVisible();
  expect((await situs.goto(`${E2E.situs()}/artikel/${id}`))?.status()).toBe(404);
});

// trace: US-1101 AC3
test("KN-3: hapus dengan alasan wajib, tampil di filter Terhapus, dipulihkan kembali tayang; tercatat E-16 tanpa teks alasan (US-1101 AC3)", async ({ browser }) => {
  const n = angka(6);
  const judul = `Artikel dihapus sintetis ${n}`;
  const alasan = `Informasi sudah tidak berlaku ${n}`;
  const id = await buatArtikel(bo, judul, `Isi artikel ${n}.`, "Edukasi");
  await bo.getByRole("button", { name: "Tayangkan" }).click();
  await bo.getByRole("alertdialog").getByRole("button", { name: "Tayangkan" }).click();
  await expect(bo.getByText("Konten ditayangkan.")).toBeVisible();
  const situs = await halamanBaru(browser);
  expect((await situs.goto(`${E2E.situs()}/artikel/${id}`))?.status()).toBe(200);

  await bukaDaftar(bo);
  await bo.getByRole("row", { name: new RegExp(judul) }).getByRole("button", { name: "Hapus" }).click();
  const dialog = bo.getByRole("alertdialog");
  // Negatif: tanpa alasan tidak terkirim.
  await dialog.getByRole("button", { name: "Hapus" }).click();
  await expect(dialog.getByText(/Alasan wajib diisi/)).toBeVisible();
  await dialog.getByLabel("Alasan (wajib)").fill(alasan);
  await cuplik(bo, "kn3-dialog-hapus");

  // bo35 negatif: galat server hapus tampil di dalam dialog, alasan tetap. Respons dicegat sekali per kasus supaya
  // sesi uji tidak benar-benar berakhir: 401 = tautan "Masuk lagi"; 422 `delete_reason` = di bawah isian alasan.
  const jalurHapus = "**/bff/backoffice/v1/contents/*/delete";
  const cegat = (status: number, metadata: Record<string, unknown>) =>
    bo.route(jalurHapus, (r) => r.fulfill({ status, contentType: "application/json", body: JSON.stringify({ metadata, data: {} }) }), { times: 1 });
  await cegat(401, { rc: RC.belumLogin, message: "Belum login" });
  await dialog.getByRole("button", { name: "Hapus" }).click();
  const galatSesi = dialog.getByRole("alert").filter({ hasText: "Konten belum dihapus" });
  await expect(galatSesi).toContainText("Sesi Anda berakhir");
  await expect(galatSesi.getByRole("link", { name: "Masuk lagi" })).toHaveAttribute("href", /\/auth\/login\?return_to=/);
  await expect(dialog.getByLabel("Alasan (wajib)")).toHaveValue(alasan);
  await expect(bo.getByText("Tidak ada akses")).toHaveCount(0);
  await cuplik(bo, "kn3-dialog-hapus-401");
  await cegat(422, { rc: RC.dataTidakValid, message: "Data tidak valid", errors: [{ field: "delete_reason", code: "too_long", message: "Alasan paling banyak 500 karakter" }] });
  await dialog.getByRole("button", { name: "Hapus" }).click();
  await expect(dialog.getByText("Alasan paling banyak 500 karakter")).toBeVisible();
  await expect(dialog.getByLabel("Alasan (wajib)")).toHaveAttribute("aria-invalid", "true");
  await expect(dialog.getByText("Konten belum dihapus")).toHaveCount(0);
  await expect(dialog.getByRole("link", { name: "Masuk lagi" })).toHaveCount(0);
  await cuplik(bo, "kn3-dialog-hapus-422");

  await dialog.getByRole("button", { name: "Hapus" }).click();
  await expect(bo.getByText("Konten dihapus. Konten dapat dipulihkan dari filter Terhapus.")).toBeVisible();
  await expect(bo.getByRole("row", { name: new RegExp(judul) })).toHaveCount(0);
  expect((await situs.goto(`${E2E.situs()}/artikel/${id}`))?.status()).toBe(404);

  await bo.getByLabel("Status").selectOption({ label: "Terhapus" });
  const terhapus = bo.getByRole("row", { name: new RegExp(judul) });
  await expect(terhapus.getByRole("cell", { name: alasan })).toBeVisible();
  await cuplik(bo, "kn3-filter-terhapus");
  await terhapus.getByRole("button", { name: "Pulihkan" }).click();
  await expect(bo.getByText("Konten dipulihkan dan kembali tayang di kanalnya.")).toBeVisible();
  await expect(bo.getByRole("row", { name: new RegExp(judul) })).toHaveCount(0);

  // Pemulihan mengembalikan konten ke keadaan sebelum dihapus (ADR-003: hanya penanda hapus yang dibersihkan): konten
  // yang tadinya tayang kembali Tayang dan tampil lagi di situs.
  await bo.getByLabel("Status").selectOption({ label: "Tayang" });
  await expect(bo.getByRole("row", { name: new RegExp(judul) }).getByText("Tayang", { exact: true })).toBeVisible();
  expect((await situs.goto(`${E2E.situs()}/artikel/${id}`))?.status()).toBe(200);

  await tungguRelayAudit();
  const jumlah = (aksi: string): number =>
    Number(
      sqlAudit(
        `SELECT count(*) FROM audit.audit_event WHERE event_code = 'e_16' AND action_name = :'aksi'
            AND object_type = 'cms_content' AND object_id = :'id' AND actor_account_id = :'aktor' AND outcome = 'success'`,
        { aksi, id, aktor: admin.accountId },
      ),
    );
  expect(jumlah("cms_content_deleted")).toBe(1);
  expect(jumlah("cms_content_restored")).toBe(1);
  const isiAudit = sqlAudit(
    "SELECT coalesce(string_agg(row_to_json(e)::text, E'\\n'), '') FROM audit.audit_event e WHERE object_id = :'id'",
    { id },
  );
  expect(isiAudit.includes(alasan), "teks alasan hapus muncul di audit").toBe(false);
});

// trace: CR-063 (KEPUTUSAN-1850), US-1101
test("KN-4: Admin Konten tanpa aplikasi Situs Ruang Sehat tidak dapat membuka atau mengubah konten (CR-063)", async ({ browser }) => {
  const lain = await buatAdmin("konten-tanpa-situs", ["content"], ["patient_app"]);
  const p = await halamanBaru(browser);
  await masuk(p, E2E.backoffice(), lain.akun);
  await p.goto(`${E2E.backoffice()}/konten`);
  await expect(p.getByRole("heading", { level: 1, name: "Anda belum memiliki akses ke Situs Ruang Sehat" })).toBeVisible();
  await expect(p.getByRole("link", { name: "Buat konten" })).toHaveCount(0);
  await cuplik(p, "kn4-tanpa-aplikasi");

  // Backend ikut menolak (bukan hanya menu yang disembunyikan): baca dan buat konten 403, tanpa konten baru.
  const judul = `Konten ditolak sintetis ${angka(6)}`;
  const daftar = await bff(p, "GET", "/backoffice/v1/contents");
  expect(daftar.status).toBe(403);
  expect(rc(daftar.teks)).toBe(RC.tidakDiizinkan);
  const buat = await bff(p, "POST", "/backoffice/v1/contents", {
    content_type: "article",
    title: judul,
    body: "Isi",
    channel: "site",
    site_page: "articles",
  });
  expect(buat.status).toBe(403);
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.cms_content WHERE title = :'judul'", { judul })).toBe("0");
});
