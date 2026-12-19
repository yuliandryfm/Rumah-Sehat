// US-205 AC1: uji ujung ke ujung pendaftaran rekanan di Back Office pada peramban sungguhan. Verifikator mendaftarkan
// klinik sekaligus outlet dengan dokumen izin usaha (unggah lewat URL bertanda tangan, ADR-018); rekanan tersimpan
// Menunggu verifikasi dengan tiga syarat tampil belum terpenuhi; galat isian tampil di isiannya; pendaftaran dihapus
// lunak dengan alasan dan hilang dari daftar; peran lain tidak melihat menu dan ditolak. US-205 AC2: Verifikator
// menyetujui dokumen izin lalu memverifikasi rekanan (Aktif); dokumen kedaluwarsa tidak dapat disetujui; dokumen dan
// pendaftaran ditolak dengan alasan; pendaftaran Ditolak dapat dihapus (TD-656). TD-656: data pendaftaran Menunggu
// verifikasi dapat diubah, versi basi ditolak dengan tawaran muat ulang. TD-761: nama badan usaha berubah setelah
// dokumen disetujui = dokumen kembali Menunggu pemeriksaan (KEPUTUSAN-1824); rekanan Aktif dapat diubah nama tampil,
// alamat, dan zona waktunya (KEPUTUSAN-1823). TD-764: nama badan usaha rekanan Aktif diubah dengan konfirmasi =
// rekanan kembali ke Menunggu verifikasi lalu aktif lagi lewat alur verifikasi (KEPUTUSAN-1832). TD-760: keputusan
// atas data yang sudah berubah ditolak lalu dimuat ulang. Data sintetis.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-pendaftaran-rekanan.spec.ts` (stack sekali pakai),
// bukan oleh vitest atau scripts/verify.sh. Mode serial. Tangkapan layar desain hanya bila `E2E_TANGKAPAN=<direktori>`.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { masuk, pngSintetis } from "./lib/alur.ts";
import { buatAdmin, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { tangkap } from "./lib/mutasi.ts";

test.describe.configure({ mode: "serial" });

const konteks: BrowserContext[] = [];
const AKHIRAN = String(Date.now()).slice(-6);
const NAMA_TAMPIL = `Klinik Sehat Uji ${AKHIRAN}`;
const NAMA_BADAN = `PT Klinik Sehat Uji ${AKHIRAN}`;
let verifikator: Page;
let layanan: Page;
let rekanan = "";
/** Rekanan lab yang diverifikasi di PR-6 (Aktif), dipakai PR-6b. */
let labAktif = "";

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  const [v, cs] = [await buatAdmin("verifikator-onboarding", ["verifier"]), await buatAdmin("layanan-onboarding", ["customer_service"])];
  verifikator = await konteksBaru(browser, true);
  await masuk(verifikator, E2E.backoffice(), v.akun);
  layanan = await konteksBaru(browser);
  await masuk(layanan, E2E.backoffice(), cs.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("PR-1: Verifikator membuka daftar lewat menu dan formulir; isian kosong ditandai tanpa menyimpan", async () => {
  await verifikator.goto(`${E2E.backoffice()}/aplikasi/rekanan`);
  // Sejak TD-658 menu yang tidak muat di baris tab ada di panel "Lainnya".
  const menu = verifikator.locator(`a[href="/pendaftaran-rekanan"]:visible`);
  if ((await menu.count()) === 0) await verifikator.getByRole("button", { name: /^Lainnya/ }).click();
  await menu.first().click();
  await expect(verifikator.getByRole("heading", { level: 1, name: "Pendaftaran rekanan" })).toBeVisible();
  await verifikator.getByRole("link", { name: /Daftarkan rekanan/ }).click();
  await expect(verifikator.getByRole("heading", { level: 1, name: "Daftarkan rekanan" })).toBeVisible();
  await tangkap(verifikator, "01-form-kosong");
  await verifikator.getByRole("button", { name: "Simpan pendaftaran" }).click();
  await expect(verifikator.getByText("Nama badan usaha wajib diisi")).toBeVisible();
  await expect(verifikator.getByText("Pilih berkas dokumen")).toBeVisible();
  await tangkap(verifikator, "02-form-galat");
});

test("PR-2: klinik sekaligus outlet dengan dua dokumen izin tersimpan Menunggu verifikasi; rekening tidak diisi di sini", async () => {
  const p = verifikator;
  await p.getByLabel("Nama badan usaha").fill(NAMA_BADAN);
  await p.getByLabel("Nama tampil").fill(NAMA_TAMPIL);
  await p.getByRole("radio", { name: "Klinik", exact: true }).check();
  await p.getByRole("checkbox", { name: /sekaligus outlet/ }).check();
  await p.getByLabel("Alamat usaha").fill("Jl. Kesehatan Uji No. 1");
  await p.getByLabel("Provinsi").fill("DKI Jakarta");
  await p.getByLabel("Kota/kabupaten").fill("Jakarta Selatan");
  await p.getByLabel("Kode pos (opsional)").fill("12345");
  await p.getByRole("radio", { name: "WIB" }).check();
  await p.getByRole("radio", { name: "Sistem sendiri" }).check();
  await p.getByLabel("Berkas dokumen").first().setInputFiles({ name: "izin-usaha.png", mimeType: "image/png", buffer: pngSintetis(91) });
  await p.getByLabel("Nomor dokumen (opsional)").first().fill(`NIB-UJI-${AKHIRAN}`);
  await p.getByLabel("Tanggal terbit (opsional)").first().fill("2026-01-02");
  await p.getByLabel("Berlaku sampai (opsional)").first().fill("2031-01-02");
  await p.getByRole("button", { name: "Tambah dokumen" }).click();
  await p.getByLabel("Berkas dokumen").nth(1).setInputFiles({ name: "izin-lain.png", mimeType: "image/png", buffer: pngSintetis(92) });
  await expect(p.getByText("Diisi Keuangan setelah rekanan terdaftar")).toBeVisible();
  await tangkap(p, "03-form-terisi");
  await p.setViewportSize({ width: 390, height: 844 });
  await tangkap(p, "04-form-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });
  await p.getByRole("button", { name: "Simpan pendaftaran" }).click();

  await expect(p.getByRole("heading", { level: 1, name: NAMA_TAMPIL })).toBeVisible({ timeout: 30_000 });
  await expect(p.getByText("Rekanan terdaftar")).toBeVisible();
  await expect(p.getByText("Menunggu verifikasi").first()).toBeVisible();
  await expect(p.getByText("Klinik, Outlet")).toBeVisible();
  await expect(p.getByRole("list", { name: "Syarat tampil untuk pasien" })).toContainText("Dokumen disetujui: belum");
  await expect(p.getByRole("button", { name: /Buka dokumen izin usaha/ })).toHaveCount(2);
  rekanan = new URL(p.url()).pathname.split("/").pop() ?? "";
  expect(rekanan).toMatch(/^[0-9a-f-]{36}$/);
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.partner_license_document WHERE partner_id = :'p' AND review_status = 'pending'", { p: rekanan })).toBe("2");
  expect(sql(E2E.dbSuperuser(), "SELECT lifecycle_status FROM app.partner WHERE id = :'p'", { p: rekanan })).toBe("pending_verification");
  await tangkap(p, "05-detail-baru");
  await p.setViewportSize({ width: 390, height: 844 });
  await tangkap(p, "06-detail-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });
});

test("PR-3: daftar menampilkan rekanan baru dengan status dan syarat tampil", async () => {
  const p = verifikator;
  await p.goto(`${E2E.backoffice()}/pendaftaran-rekanan`);
  await p.getByLabel("Cari nama rekanan atau kota").fill(NAMA_TAMPIL);
  const baris = p.getByRole("table", { name: "Pendaftaran rekanan" }).getByRole("row").filter({ hasText: NAMA_TAMPIL });
  await expect(baris).toContainText("Menunggu verifikasi");
  await expect(baris).toContainText("Klinik + outlet");
  await p.getByLabel("Cari nama rekanan atau kota").fill("");
  await tangkap(p, "07-daftar");
  await p.setViewportSize({ width: 390, height: 844 });
  await tangkap(p, "08-daftar-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });
});

test("PR-3b: Verifikator mengubah data pendaftaran Menunggu verifikasi; kemampuan ikut berganti; versi basi ditolak lalu dimuat ulang (TD-656)", async () => {
  const p = verifikator;
  await p.goto(`${E2E.backoffice()}/pendaftaran-rekanan/${rekanan}`);
  await p.getByRole("link", { name: "Ubah data" }).click();
  await expect(p.getByRole("heading", { level: 1, name: "Ubah data rekanan" })).toBeVisible();
  await expect(p.getByLabel("Nama tampil")).toHaveValue(NAMA_TAMPIL);
  await tangkap(p, "06b-ubah-terisi");
  await p.setViewportSize({ width: 390, height: 844 });
  await tangkap(p, "06c-ubah-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });

  // Tanpa perubahan: tidak ada panggilan simpan.
  await p.getByRole("button", { name: "Simpan perubahan" }).click();
  await expect(p.getByText("Belum ada perubahan")).toBeVisible();

  // Verifikator lain (disimulasikan lewat database) mengubah kota lebih dulu: simpan ditolak 3504, lalu muat ulang.
  sql(E2E.dbSuperuser(), "UPDATE app.partner SET city_name = 'Jakarta Timur' WHERE id = :'p'", { p: rekanan });
  await p.getByLabel("Kota/kabupaten").fill("Jakarta Barat");
  await p.getByRole("button", { name: "Simpan perubahan" }).click();
  await expect(p.getByText("Data rekanan sudah berubah")).toBeVisible();
  await tangkap(p, "06d-ubah-versi-basi");
  await p.getByRole("button", { name: "Muat data terbaru" }).click();
  await expect(p.getByLabel("Kota/kabupaten")).toHaveValue("Jakarta Timur");

  // Klinik + outlet menjadi klinik saja di zona WITA.
  await p.getByRole("checkbox", { name: /sekaligus outlet/ }).uncheck();
  await p.getByRole("radio", { name: "WITA" }).check();
  await p.getByLabel("Nama tampil").fill(`${NAMA_TAMPIL} Pusat`);
  await p.getByRole("button", { name: "Simpan perubahan" }).click();
  await expect(p.getByRole("heading", { level: 1, name: `${NAMA_TAMPIL} Pusat` })).toBeVisible({ timeout: 30_000 });
  await expect(p.getByText("Data rekanan diperbarui")).toBeVisible();
  await expect(p.getByText("WITA (Asia/Makassar)")).toBeVisible();
  expect(new URL(p.url()).pathname).toBe(`/pendaftaran-rekanan/${rekanan}`);
  expect(sql(E2E.dbSuperuser(), "SELECT string_agg(capability, ',' ORDER BY capability) FROM app.partner_capability WHERE partner_id = :'p' AND deleted_at IS NULL", { p: rekanan })).toBe("clinic");
  await tangkap(p, "06e-detail-diubah");
  await p.setViewportSize({ width: 390, height: 844 });
  await tangkap(p, "06f-detail-diubah-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });
});

test("PR-3c: keputusan atas data yang berubah ditolak lalu dimuat ulang (TD-760); nama badan berubah mengembalikan dokumen disetujui ke pemeriksaan (KEPUTUSAN-1824)", async () => {
  const p = verifikator;
  const dokumenPertama = () =>
    sql(E2E.dbSuperuser(), "SELECT review_status FROM app.partner_license_document WHERE partner_id = :'p' ORDER BY created_at, id LIMIT 1", { p: rekanan });
  await p.goto(`${E2E.backoffice()}/pendaftaran-rekanan/${rekanan}`);
  await expect(p.getByRole("button", { name: "Setujui dokumen izin usaha 1" })).toBeVisible();

  // Verifikator lain (disimulasikan lewat database) mengubah kota setelah halaman ini dibuka: persetujuan ditolak.
  sql(E2E.dbSuperuser(), "UPDATE app.partner SET city_name = 'Jakarta Utara' WHERE id = :'p'", { p: rekanan });
  await p.getByRole("button", { name: "Setujui dokumen izin usaha 1" }).click();
  await expect(p.getByText(/Data rekanan baru saja diubah/)).toBeVisible();
  await expect(p.getByText(/Jakarta Utara/).first()).toBeVisible();
  expect(dokumenPertama()).toBe("pending");
  await tangkap(p, "06g-keputusan-data-berubah");

  // Setelah dimuat ulang, persetujuan berhasil.
  await p.getByRole("button", { name: "Setujui dokumen izin usaha 1" }).click();
  await expect(p.getByText("1 dari 2 dokumen disetujui.")).toBeVisible();
  expect(dokumenPertama()).toBe("approved");

  // Ubah data: penjelasan dokumen disetujui, lalu peringatan saat nama badan berubah.
  await p.getByRole("link", { name: "Ubah data" }).click();
  await expect(p.getByText("1 dokumen izin sudah disetujui")).toBeVisible();
  await p.getByLabel("Nama badan usaha").fill(`${NAMA_BADAN} Baru`);
  await expect(p.getByText("1 dokumen izin akan kembali ke Menunggu pemeriksaan")).toBeVisible();
  await tangkap(p, "06h-ubah-nama-badan-dokumen");
  await p.setViewportSize({ width: 390, height: 844 });
  await tangkap(p, "06i-ubah-nama-badan-dokumen-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });
  await p.getByRole("button", { name: "Simpan perubahan" }).click();
  await expect(p.getByText("Data rekanan diperbarui, dokumen perlu diperiksa ulang")).toBeVisible({ timeout: 30_000 });
  await expect(p.getByText("0 dari 2 dokumen disetujui.")).toBeVisible();
  expect(dokumenPertama()).toBe("pending");
  expect(sql(E2E.dbSuperuser(), "SELECT legal_name FROM app.partner WHERE id = :'p'", { p: rekanan })).toBe(`${NAMA_BADAN} Baru`);
  await tangkap(p, "06j-detail-periksa-ulang");
});

test("PR-4: hapus pendaftaran wajib alasan, lalu rekanan hilang dari daftar (hapus lunak)", async () => {
  const p = verifikator;
  await p.goto(`${E2E.backoffice()}/pendaftaran-rekanan/${rekanan}`);
  await p.getByRole("button", { name: "Hapus pendaftaran" }).click();
  const dialog = p.getByRole("alertdialog");
  await dialog.getByRole("button", { name: "Hapus pendaftaran" }).click();
  await expect(dialog.getByText("Tulis alasan penghapusan.")).toBeVisible();
  await tangkap(p, "09-dialog-hapus");
  await dialog.getByLabel("Alasan penghapusan").fill("Pendaftaran uji, data rangkap");
  await dialog.getByRole("button", { name: "Hapus pendaftaran" }).click();
  await expect(p.getByRole("heading", { level: 1, name: "Pendaftaran rekanan" })).toBeVisible();
  await p.getByLabel("Cari nama rekanan atau kota").fill(NAMA_TAMPIL);
  await expect(p.getByRole("table")).toHaveCount(0);
  expect(sql(E2E.dbSuperuser(), "SELECT deleted_at IS NOT NULL FROM app.partner WHERE id = :'p'", { p: rekanan })).toBe("t");
});

test("PR-5: Layanan Pelanggan tidak melihat menu dan ditolak", async () => {
  await layanan.goto(`${E2E.backoffice()}/aplikasi/rekanan`);
  await expect(layanan.locator(`a[href="/pendaftaran-rekanan"]`)).toHaveCount(0);
  await layanan.goto(`${E2E.backoffice()}/pendaftaran-rekanan`);
  await expect(layanan.getByText("Menu ini hanya untuk Verifikator.")).toBeVisible();
});

/** Mendaftarkan rekanan lab sintetis dengan satu dokumen izin lewat formulir; mengembalikan ID rekanan. */
async function daftarkanLab(p: Page, nama: string, berakhir: string, warna: number): Promise<string> {
  await p.goto(`${E2E.backoffice()}/pendaftaran-rekanan/baru`);
  await p.getByLabel("Nama badan usaha").fill(`PT ${nama}`);
  await p.getByLabel("Nama tampil").fill(nama);
  await p.getByRole("radio", { name: "Laboratorium", exact: true }).check();
  await p.getByLabel("Alamat usaha").fill("Jl. Laboratorium Uji No. 3");
  await p.getByLabel("Provinsi").fill("Jawa Barat");
  await p.getByLabel("Kota/kabupaten").fill("Bandung");
  await p.getByRole("radio", { name: "WIB" }).check();
  await p.getByRole("radio", { name: "RME minimalis" }).check();
  await p.getByLabel("Berkas dokumen").first().setInputFiles({ name: "izin-lab.png", mimeType: "image/png", buffer: pngSintetis(warna) });
  await p.getByLabel("Nomor dokumen (opsional)").first().fill(`IZIN-LAB-${AKHIRAN}-${String(warna)}`);
  await p.getByLabel("Berlaku sampai (opsional)").first().fill(berakhir);
  await p.getByRole("button", { name: "Simpan pendaftaran" }).click();
  await expect(p.getByRole("heading", { level: 1, name: nama })).toBeVisible({ timeout: 30_000 });
  const id = new URL(p.url()).pathname.split("/").pop() ?? "";
  expect(id).toMatch(/^[0-9a-f-]{36}$/);
  return id;
}

test("PR-6: Verifikator menyetujui dokumen izin lalu memverifikasi rekanan; status Aktif (US-205 AC2)", async () => {
  const p = verifikator;
  const nama = `Lab Prima Uji ${AKHIRAN}`;
  const id = await daftarkanLab(p, nama, "2031-06-30", 93);
  await p.goto(`${E2E.backoffice()}/pendaftaran-rekanan/${id}`);
  const verif = p.getByRole("button", { name: "Verifikasi rekanan" });
  await expect(verif).toBeDisabled();
  await expect(p.getByText("0 dari 1 dokumen disetujui.")).toBeVisible();
  await tangkap(p, "10-periksa-dokumen");
  await p.setViewportSize({ width: 390, height: 844 });
  await tangkap(p, "11-periksa-dokumen-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });

  await p.getByRole("button", { name: "Setujui dokumen izin usaha 1" }).click();
  await expect(p.getByText("1 dari 1 dokumen disetujui.")).toBeVisible();
  await expect(p.getByText("Disetujui", { exact: true })).toBeVisible();
  await expect(verif).toBeEnabled();
  await verif.click();
  const dialog = p.getByRole("alertdialog");
  await expect(dialog.getByText(/berstatus Aktif/)).toBeVisible();
  await tangkap(p, "12-dialog-verifikasi");
  await dialog.getByRole("button", { name: "Verifikasi rekanan" }).click();
  await expect(p.getByText("Rekanan terverifikasi")).toBeVisible();
  await expect(p.getByText("Aktif", { exact: true }).first()).toBeVisible();
  await expect(p.getByRole("list", { name: "Syarat tampil untuk pasien" })).toContainText("Dokumen disetujui: terpenuhi");
  await expect(p.getByRole("list", { name: "Syarat tampil untuk pasien" })).toContainText("Integrasi Aktif: belum");
  await expect(p.getByRole("button", { name: "Hapus pendaftaran" })).toHaveCount(0);
  expect(sql(E2E.dbSuperuser(), "SELECT lifecycle_status FROM app.partner WHERE id = :'p'", { p: id })).toBe("active");
  expect(sql(E2E.dbSuperuser(), "SELECT review_status FROM app.partner_license_document WHERE partner_id = :'p'", { p: id })).toBe("approved");
  await tangkap(p, "13-terverifikasi");
  labAktif = id;
});

test("PR-6b: rekanan Aktif: nama tampil, alamat, dan zona waktu diubah tanpa verifikasi ulang; sumber sistem terkunci (KEPUTUSAN-1823, KEPUTUSAN-1832)", async () => {
  const p = verifikator;
  const nama = `Lab Prima Uji ${AKHIRAN}`;
  await p.goto(`${E2E.backoffice()}/pendaftaran-rekanan/${labAktif}`);
  await p.getByRole("link", { name: "Ubah data" }).click();
  await expect(p.getByRole("heading", { level: 1, name: "Ubah data rekanan" })).toBeVisible();
  await expect(p.getByText("Nama badan usaha dan jenis rekanan memerlukan verifikasi ulang")).toBeVisible();
  await expect(p.getByRole("textbox", { name: "Nama badan usaha" })).toHaveValue(`PT ${nama}`);
  await expect(p.getByRole("radio", { name: /^Laboratorium/ })).toBeChecked();
  await expect(p.getByRole("group", { name: "Data layanan rekanan berasal dari" })).toContainText("RME minimalis");
  await expect(p.getByRole("group", { name: "Data layanan rekanan berasal dari" })).toContainText("Terkunci");
  await tangkap(p, "13b-ubah-aktif");
  await p.setViewportSize({ width: 390, height: 844 });
  await tangkap(p, "13c-ubah-aktif-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });

  await p.getByLabel("Nama tampil").fill(`${nama} Dago`);
  await p.getByLabel("Alamat usaha").fill("Jl. Dago Uji No. 10");
  await p.getByRole("radio", { name: "WITA" }).check();
  await expect(p.getByText("Zona waktu berubah")).toBeVisible();
  await tangkap(p, "13d-ubah-aktif-zona");
  await p.getByRole("button", { name: "Simpan perubahan" }).click();
  await expect(p.getByRole("heading", { level: 1, name: `${nama} Dago` })).toBeVisible({ timeout: 30_000 });
  await expect(p.getByText("Data rekanan diperbarui")).toBeVisible();
  await expect(p.getByText("WITA (Asia/Makassar)")).toBeVisible();
  await expect(p.getByText("Aktif", { exact: true }).first()).toBeVisible();
  const baris = sql(
    E2E.dbSuperuser(),
    "SELECT legal_name || '|' || partner_type || '|' || system_source || '|' || lifecycle_status || '|' || time_zone FROM app.partner WHERE id = :'p'",
    { p: labAktif },
  );
  expect(baris).toBe(`PT ${nama}|lab|rme_minimal|active|Asia/Makassar`);
  expect(sql(E2E.dbSuperuser(), "SELECT review_status FROM app.partner_license_document WHERE partner_id = :'p'", { p: labAktif })).toBe("approved");
  await tangkap(p, "13e-aktif-diubah");
  await p.setViewportSize({ width: 390, height: 844 });
  await tangkap(p, "13f-aktif-diubah-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });
});

test("PR-6c: nama badan usaha rekanan Aktif diubah dengan konfirmasi; rekanan kembali ke Menunggu verifikasi, dokumen diperiksa ulang, lalu Aktif lagi (KEPUTUSAN-1832)", async () => {
  const p = verifikator;
  const nama = `Lab Prima Uji ${AKHIRAN}`;
  const badanBaru = `PT ${nama} Sejahtera`;
  await p.goto(`${E2E.backoffice()}/pendaftaran-rekanan/${labAktif}/ubah`);
  const badan = p.getByRole("textbox", { name: "Nama badan usaha" });
  await expect(badan).toHaveValue(`PT ${nama}`);
  await badan.fill(badanBaru);
  await expect(p.getByText("Rekanan akan kembali ke Menunggu verifikasi")).toBeVisible();
  await expect(p.getByText(/1 dokumen izin yang sudah disetujui kembali ke Menunggu pemeriksaan/)).toBeVisible();
  await p.getByText("Rekanan akan kembali ke Menunggu verifikasi").scrollIntoViewIfNeeded();
  await tangkap(p, "13g-aktif-nama-badan-berubah");
  await p.setViewportSize({ width: 390, height: 844 });
  await p.getByText("Rekanan akan kembali ke Menunggu verifikasi").scrollIntoViewIfNeeded();
  await tangkap(p, "13h-aktif-nama-badan-berubah-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });

  // Batal di dialog: tidak ada yang tersimpan.
  await p.evaluate(() => { window.scrollTo(0, 0); });
  await p.getByRole("button", { name: "Simpan perubahan" }).click();
  const dialog = p.getByRole("alertdialog", { name: "Kembalikan rekanan ke verifikasi?" });
  await expect(dialog.getByText(/1 dokumen izin yang sudah disetujui kembali ke Menunggu pemeriksaan/)).toBeVisible();
  await tangkap(p, "13i-dialog-verifikasi-ulang");
  await p.setViewportSize({ width: 390, height: 844 });
  await tangkap(p, "13j-dialog-verifikasi-ulang-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });
  await dialog.getByRole("button", { name: "Batal" }).click();
  await expect(dialog).toHaveCount(0);
  expect(sql(E2E.dbSuperuser(), "SELECT lifecycle_status FROM app.partner WHERE id = :'p'", { p: labAktif })).toBe("active");

  await p.getByRole("button", { name: "Simpan perubahan" }).click();
  await p.getByRole("alertdialog").getByRole("button", { name: "Simpan dan verifikasi ulang" }).click();
  await expect(p.getByText("Rekanan kembali ke Menunggu verifikasi")).toBeVisible({ timeout: 30_000 });
  await expect(p.getByText("Verifikasi ulang", { exact: true })).toBeVisible();
  await expect(p.getByText("Menunggu verifikasi", { exact: true }).first()).toBeVisible();
  await expect(p.getByRole("button", { name: "Hapus pendaftaran" })).toHaveCount(0);
  expect(
    sql(
      E2E.dbSuperuser(),
      "SELECT legal_name || '|' || lifecycle_status || '|' || (reverification_requested_at IS NOT NULL)::text FROM app.partner WHERE id = :'p'",
      { p: labAktif },
    ),
  ).toBe(`${badanBaru}|pending_verification|true`);
  expect(sql(E2E.dbSuperuser(), "SELECT review_status FROM app.partner_license_document WHERE partner_id = :'p'", { p: labAktif })).toBe("pending");
  await tangkap(p, "13k-kembali-verifikasi");
  await p.setViewportSize({ width: 390, height: 844 });
  await tangkap(p, "13l-kembali-verifikasi-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });

  // Alur verifikasi biasa: dokumen diperiksa ulang, lalu rekanan diverifikasi dan Aktif lagi.
  await p.getByRole("button", { name: "Setujui dokumen izin usaha 1" }).click();
  await expect(p.getByText("1 dari 1 dokumen disetujui.")).toBeVisible();
  await p.getByRole("button", { name: "Verifikasi rekanan" }).click();
  await p.getByRole("alertdialog").getByRole("button", { name: "Verifikasi rekanan" }).click();
  await expect(p.getByText("Rekanan terverifikasi")).toBeVisible();
  expect(sql(E2E.dbSuperuser(), "SELECT lifecycle_status FROM app.partner WHERE id = :'p'", { p: labAktif })).toBe("active");
});

test("PR-7: dokumen kedaluwarsa tidak dapat disetujui; dokumen dan pendaftaran ditolak dengan alasan, lalu dapat dihapus", async () => {
  const p = verifikator;
  const nama = `Lab Lama Uji ${AKHIRAN}`;
  const id = await daftarkanLab(p, nama, "2020-01-02", 94);
  await p.goto(`${E2E.backoffice()}/pendaftaran-rekanan/${id}`);
  await expect(p.getByText("Dokumen sudah lewat tanggal berakhir dan tidak dapat disetujui.")).toBeVisible();
  await expect(p.getByRole("button", { name: "Setujui dokumen izin usaha 1" })).toHaveCount(0);

  await p.getByRole("button", { name: "Tolak dokumen izin usaha 1" }).click();
  let dialog = p.getByRole("alertdialog");
  await dialog.getByRole("button", { name: "Tolak dokumen" }).click();
  await expect(dialog.getByText("Tulis alasan penolakan.")).toBeVisible();
  await dialog.getByLabel("Alasan penolakan").fill("Izin usaha sudah berakhir");
  await tangkap(p, "14-dialog-tolak-dokumen");
  await dialog.getByRole("button", { name: "Tolak dokumen" }).click();
  await expect(p.getByText("Alasan penolakan: Izin usaha sudah berakhir")).toBeVisible();
  await expect(p.getByText(/Ada dokumen yang ditolak/)).toBeVisible();
  await expect(p.getByRole("button", { name: "Verifikasi rekanan" })).toBeDisabled();

  await p.getByRole("button", { name: "Tolak pendaftaran" }).click();
  dialog = p.getByRole("alertdialog");
  await dialog.getByLabel("Alasan penolakan").fill("Izin usaha tidak berlaku, minta rekanan mendaftar ulang");
  await tangkap(p, "15-dialog-tolak-pendaftaran");
  await dialog.getByRole("button", { name: "Tolak pendaftaran" }).click();
  await expect(p.getByText("Pendaftaran ditolak")).toBeVisible();
  await expect(p.getByText("Alasan: Izin usaha tidak berlaku, minta rekanan mendaftar ulang")).toBeVisible();
  await expect(p.getByRole("button", { name: "Verifikasi rekanan" })).toHaveCount(0);
  expect(sql(E2E.dbSuperuser(), "SELECT lifecycle_status FROM app.partner WHERE id = :'p'", { p: id })).toBe("rejected");
  await tangkap(p, "16-ditolak");
  await p.setViewportSize({ width: 390, height: 844 });
  await tangkap(p, "17-ditolak-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });

  // TD-656: pendaftaran Ditolak dapat dihapus lunak.
  await p.getByRole("button", { name: "Hapus pendaftaran" }).click();
  dialog = p.getByRole("alertdialog");
  await dialog.getByLabel("Alasan penghapusan").fill("Pendaftaran ditolak, dibersihkan");
  await dialog.getByRole("button", { name: "Hapus pendaftaran" }).click();
  await expect(p.getByRole("heading", { level: 1, name: "Pendaftaran rekanan" })).toBeVisible();
  expect(sql(E2E.dbSuperuser(), "SELECT deleted_at IS NOT NULL FROM app.partner WHERE id = :'p'", { p: id })).toBe("t");
});
