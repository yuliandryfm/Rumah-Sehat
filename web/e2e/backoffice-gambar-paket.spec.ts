// KEPUTUSAN-1471 (TD-580): Super Admin mengunggah satu gambar paket per jenis layanan di Back Office (Master jenis
// layanan); gambar berlaku untuk semua rekanan yang menyediakan layanan itu dan tampil di kartu katalog HR perusahaan.
// Alur: Super Admin membuka Master jenis layanan lewat aplikasi Umum, memilih berkas salah (ditolak di layar), mengunggah
// PNG lewat slot bertanda tangan (ADR-018), melihat gambar mini; HR perusahaan Aktif melihat gambar itu di kartu
// katalog dan langkah 1 wizard (CSP production apa adanya, `img-src 'self' blob:`). Ganti gambar menonaktifkan berkas
// lama; lepas gambar mengembalikan ilustrasi bawaan. Database dan E-14 sesuai. Keuangan tidak melihat tombol Gambar dan
// API menolak 403 tanpa perubahan.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-gambar-paket.spec.ts` (stack sekali pakai), bukan oleh
// vitest atau scripts/verify.sh. Mode serial. Cuplikan desktop 1440 dan ponsel 390 hanya bila E2E_CUPLIKAN diisi.

import { deflateSync, crc32 } from "node:zlib";
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { LABEL_DOKUMEN, aktivasiDariEmail, dataPerusahaan, daftarPerusahaan, jeda, masuk, masukPertama, unggahDokumen } from "./lib/alur.ts";
import { bff, rc } from "./lib/bff.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin, passwordAcak, sql } from "./lib/fixture.ts";
import { buatPaket, type PaketUji } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";

test.describe.configure({ mode: "serial" });

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let superAdmin: Page;
let keuangan: Page;
let hr: Page;
let paket: PaketUji;
let jenis = "";

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  // `bypassCSP` hanya untuk konteks yang mengunggah: object storage uji berupa origin http lokal yang tidak masuk
  // `connect-src` production (pola backoffice-konten.spec.ts). HR memakai CSP production apa adanya.
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  konteks.push(k);
  return k.newPage();
}

/** PNG RGB sintetis mendatar 640x360: gradasi hijau-biru dengan pita terang, supaya potongan kartu tampak di cuplikan. */
function pngGradasi(geser: number): Buffer {
  const L = 640;
  const T = 360;
  const potongan = (jenisPotongan: string, isi: Buffer): Buffer => {
    const len = Buffer.alloc(4);
    len.writeUInt32BE(isi.length);
    const ji = Buffer.concat([Buffer.from(jenisPotongan, "ascii"), isi]);
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(ji));
    return Buffer.concat([len, ji, crc]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(L, 0);
  ihdr.writeUInt32BE(T, 4);
  ihdr[8] = 8;
  ihdr[9] = 2; // RGB
  const data = Buffer.alloc((L * 3 + 1) * T);
  for (let y = 0; y < T; y += 1) {
    const o = y * (L * 3 + 1);
    data[o] = 0;
    for (let x = 0; x < L; x += 1) {
      const pita = Math.abs(((x + y + geser) % 220) - 110) < 18 ? 40 : 0;
      data[o + 1 + x * 3] = Math.min(255, 20 + Math.round((x / L) * 60) + pita);
      data[o + 2 + x * 3] = Math.min(255, 120 + Math.round((y / T) * 80) + pita);
      data[o + 3 + x * 3] = Math.min(255, 110 + Math.round(((L - x) / L) * 90) + pita);
    }
  }
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    potongan("IHDR", ihdr),
    potongan("IDAT", deflateSync(data)),
    potongan("IEND", Buffer.alloc(0)),
  ]);
}

/** Gambar yang terpasang dan berkasnya (`-` bila tidak ada). */
const gambarDb = (): string =>
  sql(
    E2E.dbSuperuser(),
    `SELECT coalesce(st.image_file_id::text, '-') || '|' || coalesce(f.bucket, '-') || '|' || coalesce(f.category, '-')
       FROM app.service_type st LEFT JOIN app.stored_file f ON f.id = st.image_file_id WHERE st.id = :'j'`,
    { j: jenis },
  );

async function auditTerkirim(): Promise<void> {
  let sisa = "";
  for (let i = 0; i < 30; i += 1) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa === "0") break;
    await jeda(1_000);
  }
  expect(sisa).toBe("0");
}

/** Membuka Master jenis layanan lewat aplikasi Umum (CR-063); tautan bisa di panel "Lainnya" (TD-658). */
async function bukaMaster(p: Page): Promise<void> {
  await p.goto(`${E2E.backoffice()}/aplikasi/umum`);
  const menu = p.getByRole("navigation", { name: "Menu" });
  const tautan = menu.getByRole("link", { name: /Master jenis layanan|Jenis layanan/ });
  if ((await tautan.count()) === 0) await menu.getByRole("button", { name: /^Lainnya/ }).click();
  await tautan.first().click();
  await expect(p).toHaveURL(/\/layanan-master$/);
  await expect(p.getByRole("table", { name: "Jenis layanan di master" })).toBeVisible();
}

const baris = (p: Page) => p.getByRole("table", { name: "Jenis layanan di master" }).getByRole("row").filter({ hasText: paket.namaLayanan });
const kartuHr = (p: Page) => p.getByRole("article", { name: paket.namaLayanan });

test.beforeAll(async ({ browser }) => {
  test.setTimeout(600_000);
  paket = buatPaket({ awalan: "Gambar", hargaRekanan: 120_000, marginBp: 1_000, min: 1, maks: 50, onsite: true });
  jenis = sql(E2E.dbSuperuser(), "SELECT service_type_id FROM app.partner_service_offer WHERE id = :'o'", { o: paket.idPaket });
  const [s, f, v] = [
    await buatAdmin("super-gambar", ["super_admin"]),
    await buatAdmin("keuangan-gambar", ["finance"]),
    await buatAdmin("verifikator-gambar", ["verifier"]),
  ];
  superAdmin = await konteksBaru(browser, true);
  await masuk(superAdmin, E2E.backoffice(), s.akun);
  keuangan = await konteksBaru(browser);
  await masuk(keuangan, E2E.backoffice(), f.akun);
  const vp = await konteksBaru(browser);
  await masuk(vp, E2E.backoffice(), v.akun);

  // Perusahaan Aktif dengan satu HR yang sudah masuk (persiapan; alurnya diuji di korporat-cr021). Unggah dokumen
  // verifikasi butuh `bypassCSP`, jadi HR pindah ke konteks CSP production sesudah perusahaan Aktif.
  const data = dataPerusahaan("G");
  const akunHr = akunBaru(data.emailHr, passwordAcak());
  const daftar = await konteksBaru(browser, true);
  await daftar.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(daftar, data);
  await aktivasiDariEmail(daftar, akunHr, emailTerpakai);
  await masukPertama(daftar, E2E.korporat(), akunHr);
  await daftar.goto(`${E2E.korporat()}/verifikasi`);
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(daftar, label, 70 + i * 35);
  await vp.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await vp.getByRole("button", { name: `Buka pengajuan ${data.namaBadan}` }).click();
  await vp.getByRole("region", { name: "Detail perusahaan" }).getByRole("button", { name: "Setujui" }).click();
  await expect(vp.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();
  hr = await konteksBaru(browser);
  await masuk(hr, E2E.korporat(), akunHr);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("GP-1: tanpa gambar, kartu katalog HR memakai ilustrasi bawaan; Master jenis layanan menampilkan Belum ada", async () => {
  expect(gambarDb()).toBe("-|-|-");
  await hr.goto(`${E2E.korporat()}/katalog`);
  await expect(kartuHr(hr)).toBeVisible();
  await expect(kartuHr(hr).locator(".kp-kartu-paket__media")).toHaveAttribute("data-gambar", "pengganti");
  await bukaMaster(superAdmin);
  await expect(baris(superAdmin).getByText("Belum ada")).toBeVisible();
});

test("GP-2: Super Admin: berkas salah ditolak di layar; PNG diunggah, pratinjau dan gambar mini tampil; DB bucket katalog publik; E-14", async () => {
  await baris(superAdmin).getByRole("button", { name: `Gambar paket ${paket.namaLayanan}` }).click();
  const dialog = superAdmin.getByRole("dialog", { name: `Gambar paket ${paket.namaLayanan}` });
  await expect(dialog.getByText("Belum ada gambar. Kartu katalog memakai ilustrasi bawaan.")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Lepas gambar" })).toHaveCount(0);
  await dialog.getByLabel("Pilih gambar").setInputFiles({ name: "paket.gif", mimeType: "image/gif", buffer: Buffer.from("GIF89a") });
  await expect(dialog.getByText("Pilih gambar JPG atau PNG.")).toBeVisible();
  expect(gambarDb()).toBe("-|-|-");

  await dialog.getByLabel("Pilih gambar").setInputFiles({ name: "paket-mcu.png", mimeType: "image/png", buffer: pngGradasi(0) });
  await expect(dialog.getByText("Gambar baru (belum disimpan)")).toBeVisible();
  await cuplik(superAdmin, "60-gambar-paket-dialog");
  await dialog.getByRole("button", { name: "Simpan gambar" }).click();
  await expect(superAdmin.getByText(`Gambar paket ${paket.namaLayanan} disimpan.`, { exact: false })).toBeVisible({ timeout: 30_000 });
  await expect(dialog).toHaveCount(0);
  await expect(baris(superAdmin).locator(".bo-gambar-mini img")).toBeVisible();
  const [berkas, bucket, kategori] = gambarDb().split("|");
  expect(bucket).toBe("public_catalog");
  expect(kategori).toBe("service_type_image");
  expect(berkas).toMatch(/^[0-9a-f-]{36}$/);
  await cuplik(superAdmin, "61-master-layanan-bergambar");

  await auditTerkirim();
  expect(
    sql(
      E2E.dbAudit(),
      "SELECT string_agg(event_code || ':' || action_name || ':' || coalesce(before_values ->> 'image_file_id', '-') || '>' || coalesce(after_values ->> 'image_file_id', '-'), ',' ORDER BY occurred_at) FROM audit.audit_event WHERE object_type = 'service_type' AND object_id = :'j' AND action_name LIKE 'service_type_image%'",
      { j: jenis },
    ),
  ).toBe(`e_14:service_type_image_set:->${String(berkas)}`);
});

test("GP-3: HR melihat gambar paket di kartu katalog dan langkah 1 wizard (CSP production, gambar termuat)", async () => {
  await hr.goto(`${E2E.korporat()}/katalog`);
  const media = kartuHr(hr).locator(".kp-kartu-paket__media");
  await expect(media).toHaveAttribute("data-gambar", "ada", { timeout: 15_000 });
  const img = media.locator("img");
  await expect(img).toHaveAttribute("src", /^blob:/);
  await expect.poll(() => img.evaluate((e) => (e as HTMLImageElement).naturalWidth)).toBe(640);
  await cuplik(hr, "62-katalog-hr-bergambar");
  await kartuHr(hr).getByRole("link", { name: `Pilih layanan ${paket.namaLayanan} di ${paket.namaRekanan}` }).click();
  await hr.waitForURL(/\/pesanan\/baru\?paket=/);
  await hr.goto(`${E2E.korporat()}/pesanan/baru`);
  const kartuWizard = kartuHr(hr).locator(".kp-kartu-paket__media");
  await expect(kartuWizard).toHaveAttribute("data-gambar", "ada", { timeout: 15_000 });
  await cuplik(hr, "63-wizard-langkah-1-bergambar");
});

test("GP-4: Keuangan tidak melihat tombol Gambar; API tulis menolak 403 tanpa perubahan", async () => {
  const sebelum = gambarDb();
  await bukaMaster(keuangan);
  await expect(baris(keuangan).getByRole("button", { name: `Gambar paket ${paket.namaLayanan}` })).toHaveCount(0);
  await expect(baris(keuangan).locator(".bo-gambar-mini img")).toBeVisible();
  const hapus = await bff(keuangan, "DELETE", `/backoffice/v1/service-types/${jenis}/image`);
  expect(hapus.status).toBe(403);
  expect(rc(hapus.teks)).toBe(RC.tidakDiizinkan);
  const slot = await bff(keuangan, "POST", `/backoffice/v1/service-types/${jenis}/image-upload-slots`, { content_type: "image/png", size_bytes: 100 });
  expect(slot.status).toBe(403);
  expect(gambarDb()).toBe(sebelum);
});

test("GP-5: ganti gambar menonaktifkan berkas lama; lepas gambar mengembalikan ilustrasi bawaan di katalog HR; E-14 lengkap", async () => {
  const lama = gambarDb().split("|")[0] ?? "";
  await bukaMaster(superAdmin);
  await baris(superAdmin).getByRole("button", { name: `Gambar paket ${paket.namaLayanan}` }).click();
  const dialog = superAdmin.getByRole("dialog", { name: `Gambar paket ${paket.namaLayanan}` });
  await expect(dialog.getByText("Gambar sekarang")).toBeVisible();
  await dialog.getByLabel("Ganti gambar").setInputFiles({ name: "paket-baru.png", mimeType: "image/png", buffer: pngGradasi(90) });
  await dialog.getByRole("button", { name: "Simpan gambar" }).click();
  await expect(superAdmin.getByText(`Gambar paket ${paket.namaLayanan} disimpan.`, { exact: false })).toBeVisible({ timeout: 30_000 });
  const baru = gambarDb().split("|")[0] ?? "";
  expect(baru).not.toBe(lama);
  expect(sql(E2E.dbSuperuser(), "SELECT deleted_at IS NOT NULL AND delete_reason = 'service_type_image_replaced' FROM app.stored_file WHERE id = :'f'", { f: lama })).toBe("t");
  // Berkas lama tidak dapat dibaca HR lagi.
  const lamaHr = await bff(hr, "GET", `/v1/corporate/service-type-images/${lama}`);
  expect(lamaHr.status).toBe(404);

  await baris(superAdmin).getByRole("button", { name: `Gambar paket ${paket.namaLayanan}` }).click();
  await dialog.getByRole("button", { name: "Lepas gambar" }).click();
  await expect(superAdmin.getByText(`Gambar paket ${paket.namaLayanan} dilepas.`, { exact: false })).toBeVisible();
  await expect(baris(superAdmin).getByText("Belum ada")).toBeVisible();
  expect(gambarDb()).toBe("-|-|-");
  expect(sql(E2E.dbSuperuser(), "SELECT delete_reason FROM app.stored_file WHERE id = :'f'", { f: baru })).toBe("service_type_image_removed");

  await hr.goto(`${E2E.korporat()}/katalog`);
  await expect(kartuHr(hr).locator(".kp-kartu-paket__media")).toHaveAttribute("data-gambar", "pengganti");

  await auditTerkirim();
  expect(
    sql(
      E2E.dbAudit(),
      "SELECT string_agg(action_name, ',' ORDER BY occurred_at) FROM audit.audit_event WHERE event_code = 'e_14' AND object_type = 'service_type' AND object_id = :'j' AND action_name LIKE 'service_type_image%'",
      { j: jenis },
    ),
  ).toBe("service_type_image_set,service_type_image_set,service_type_image_removed");
});
