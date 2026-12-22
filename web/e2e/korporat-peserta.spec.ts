// CR-051 P2: uji ujung ke ujung menu Peserta web korporat di peramban sungguhan, dari sisi HR (US-1918 AC1-AC5,
// AC7, AC9-AC13; KEPUTUSAN-1420, KEPUTUSAN-1422, KEPUTUSAN-1426, KEPUTUSAN-1450, KEPUTUSAN-1453).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh korporat-peserta.spec.ts` (stack sekali pakai yang sama dengan
// korporat-cr021.spec.ts; KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Skenario berurutan dan berbagi
// keadaan (dua perusahaan Aktif, peserta sintetis), mode serial. Semua data peserta sintetis (domain `uji.invalid`,
// nama tanpa orang nyata; ADR-028 Konsekuensi, TD-144). Akun HR dan Verifikator lewat alur yang sama dengan
// korporat-pesan.spec.ts; rahasia uji hanya di memori proses, tidak dicetak.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import {
  LABEL_DOKUMEN,
  aktivasiDariEmail,
  dataPerusahaan,
  daftarPerusahaan,
  masuk,
  masukPertama,
  unggahDokumen,
} from "./lib/alur.ts";
import { bff, rc } from "./lib/bff.ts";
import { buatAdmin, emailAcak, passwordAcak, uuidv7 } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";
import { jumlahSnapshotPeserta, pesananBerisiPeserta } from "./lib/peserta-pesanan.ts";

const NAMA_BULAN = ["Januari", "Februari", "Maret", "April", "Mei", "Juni", "Juli", "Agustus", "September", "Oktober", "November", "Desember"];

test.describe.configure({ mode: "serial" });

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let halamanA: Page;
let halamanB: Page;

/** Peserta sintetis perusahaan A. Email acak per run; nomor HP sintetis berawalan 0812 (format US-105 AC1a). */
const BUDI = { nama: "Budi Santoso Uji", email: emailAcak("peserta-budi"), lahir: "1990-05-17", induk: "KRY-001" };
const DEWI = { nama: "Dewi Lestari Uji", hp: "081200002051", lahir: "1992-01-02", induk: "KRY-002" };
let idBudi = "";

/** Konteks peramban baru per aktor. `bypassCSP` hanya untuk unggah dokumen (object storage uji http, TD-190). */
async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

/** Perusahaan Aktif dengan satu HR yang sudah masuk (persiapan, bukan skenario; alurnya diuji di korporat-cr021). */
async function perusahaanAktif(browser: Browser, verifikator: Page, huruf: string): Promise<Page> {
  const data = dataPerusahaan(huruf);
  const hr = akunBaru(data.emailHr, passwordAcak());
  const p = await konteksBaru(browser, true);
  await p.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(p, data);
  await aktivasiDariEmail(p, hr, emailTerpakai);
  await masukPertama(p, E2E.korporat(), hr);
  await p.goto(`${E2E.korporat()}/verifikasi`);
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(p, label, 70 + i * 35);
  await verifikator.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await verifikator.getByRole("button", { name: `Buka pengajuan ${data.namaBadan}` }).click();
  await verifikator.getByRole("region", { name: "Detail perusahaan" }).getByRole("button", { name: "Setujui" }).click();
  await expect(verifikator.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();
  return p;
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(900_000);
  const verifikator = await buatAdmin("verifikator-peserta", ["verifier"]);
  const vp = await konteksBaru(browser);
  await masuk(vp, E2E.backoffice(), verifikator.akun);
  halamanA = await perusahaanAktif(browser, vp, "R");
  halamanB = await perusahaanAktif(browser, vp, "S");
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

/**
 * Isi formulir peserta (tambah atau ubah). Isian yang tidak disebut dibiarkan. `lahir` ditulis `YYYY-MM-DD` lalu
 * diisikan ke kelompok tanggal lahir: tanggal, pilihan bulan, tahun (KEPUTUSAN-1487).
 */
async function isiFormulir(
  p: Page,
  i: { nama?: string; email?: string; hp?: string; lahir?: string; induk?: string },
): Promise<void> {
  if (i.nama !== undefined) await p.getByLabel("Nama lengkap").fill(i.nama);
  if (i.email !== undefined) await p.getByLabel("Email", { exact: true }).fill(i.email);
  if (i.hp !== undefined) await p.getByLabel("Nomor HP").fill(i.hp);
  if (i.lahir !== undefined) {
    const [tahun = "", bulan = "", hari = ""] = i.lahir.split("-");
    const kelompok = p.getByRole("group", { name: "Tanggal lahir" });
    await kelompok.getByLabel("Tanggal", { exact: true }).fill(String(Number(hari)));
    await kelompok.getByLabel("Bulan", { exact: true }).click();
    await p.getByRole("option", { name: NAMA_BULAN[Number(bulan) - 1] ?? "" }).click();
    await kelompok.getByLabel("Tahun", { exact: true }).fill(tahun);
  }
  if (i.induk !== undefined) await p.getByLabel("Nomor induk karyawan (opsional)").fill(i.induk);
}

function tabelPeserta(p: Page) {
  return p.getByRole("table", { name: /urut nama$/ });
}

test("PE-1: menu Peserta aktif (bukan 'segera hadir'); daftar kosong menampilkan 'Belum ada peserta' dan 'Tambah peserta' (US-1918 AC1)", async () => {
  await halamanA.goto(`${E2E.korporat()}/`);
  const menu = halamanA.getByRole("navigation", { name: "Menu" });
  await expect(menu).not.toContainText("segera hadir");
  await menu.getByRole("link", { name: "Peserta" }).click();
  await halamanA.waitForURL(/\/peserta$/);
  await expect(halamanA.getByRole("heading", { level: 1 })).toHaveText("Peserta");
  await expect(menu.getByRole("link", { name: "Peserta" })).toHaveAttribute("aria-current", "page");
  const kosong = halamanA.getByRole("region", { name: "Belum ada peserta" });
  await expect(kosong).toBeVisible();
  await expect(kosong.getByRole("link", { name: "Tambah peserta" })).toHaveAttribute("href", "/peserta/tambah");
});

test("PE-2: tambah dua peserta lewat formulir; tombol simpan tidak pernah nonaktif dan isian kosong ditolak di layar tanpa permintaan (AC3, AC4, KEPUTUSAN-168)", async () => {
  await halamanA.getByRole("link", { name: "Tambah peserta" }).first().click();
  await halamanA.waitForURL(/\/peserta\/tambah$/);
  await expect(halamanA.getByRole("heading", { level: 1 })).toHaveText("Tambah peserta");
  const simpan = halamanA.getByRole("button", { name: "Simpan peserta" });
  await expect(simpan).toBeEnabled();
  let kiriman = 0;
  const hitung = (r: { url(): string; method(): string }) => {
    if (r.method() === "POST" && r.url().includes("/bff/v1/corporate/participants")) kiriman += 1;
  };
  halamanA.on("request", hitung);
  await simpan.click();
  await expect(halamanA.getByText("Nama wajib diisi")).toBeVisible();
  await expect(halamanA.getByText("Isi email atau nomor HP")).toBeVisible();
  await expect(halamanA.getByLabel("Nama lengkap")).toBeFocused();
  expect(kiriman).toBe(0);
  halamanA.off("request", hitung);

  await isiFormulir(halamanA, { nama: BUDI.nama, email: BUDI.email, lahir: BUDI.lahir, induk: BUDI.induk });
  await simpan.click();
  const pesan = halamanA.getByRole("status").filter({ hasText: "Peserta disimpan" });
  await expect(pesan).toContainText(`${BUDI.nama} sudah masuk daftar peserta.`);
  const tautan = pesan.getByRole("link", { name: `Lihat data ${BUDI.nama}` });
  idBudi = ((await tautan.getAttribute("href")) ?? "").split("/").pop() ?? "";
  // ID peserta dibuat klien sebagai UUIDv7 (idempotensi, KU-05).
  expect(idBudi).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
  await expect(halamanA.getByLabel("Nama lengkap")).toHaveValue("");

  await isiFormulir(halamanA, { nama: DEWI.nama, hp: DEWI.hp, lahir: DEWI.lahir, induk: DEWI.induk });
  await simpan.click();
  await expect(halamanA.getByRole("status").filter({ hasText: "Peserta disimpan" })).toContainText(`${DEWI.nama} sudah masuk daftar peserta.`);

  await halamanA.goto(`${E2E.korporat()}/peserta`);
  const tabel = tabelPeserta(halamanA);
  // Urut nama; kontak tersamar dari server (KEPUTUSAN-1422): email huruf pertama + ***, nomor HP 4 digit terakhir.
  await expect(tabel.getByRole("row")).toHaveCount(3);
  const baris = tabel.getByRole("row");
  await expect(baris.nth(1)).toContainText(BUDI.nama);
  await expect(baris.nth(1)).toContainText(`No. induk ${BUDI.induk}`);
  await expect(baris.nth(1)).toContainText(`p***@uji.invalid`);
  await expect(baris.nth(2)).toContainText(DEWI.nama);
  await expect(baris.nth(2)).toContainText("•••• 2051");
  expect(await halamanA.locator("main").innerText()).not.toContain(BUDI.email);
  expect(await halamanA.locator("main").innerText()).not.toContain(DEWI.hp);
});

test("PE-3: negatif ganda: email dan nomor induk karyawan yang sudah dipakai ditolak per isian (409 3126), tanpa data peserta lain dan tanpa peserta baru (AC5)", async () => {
  await halamanA.goto(`${E2E.korporat()}/peserta/tambah`);
  await isiFormulir(halamanA, { nama: "Agus Setiawan Uji", email: BUDI.email.toUpperCase(), lahir: "1988-03-04", induk: "kry-001" });
  const jawab = halamanA.waitForResponse((r) => r.request().method() === "POST" && r.url().endsWith("/bff/v1/corporate/participants"));
  await halamanA.getByRole("button", { name: "Simpan peserta" }).click();
  const r = await jawab;
  expect(r.status()).toBe(409);
  expect(rc(await r.text())).toBe(RC.pesertaDuplikat);
  await expect(halamanA.getByText("Email sudah dipakai peserta lain di perusahaan Anda")).toBeVisible();
  await expect(halamanA.getByText("Nomor induk karyawan sudah dipakai peserta lain di perusahaan Anda")).toBeVisible();
  await expect(halamanA.getByLabel("Email", { exact: true })).toHaveAttribute("aria-invalid", "true");
  await expect(halamanA.getByLabel("Email", { exact: true })).toBeFocused();
  // Isian yang benar tidak hilang (AC4); pesan tidak menyebut nama peserta lain.
  await expect(halamanA.getByLabel("Nama lengkap")).toHaveValue("Agus Setiawan Uji");
  await expect(halamanA.locator("main")).not.toContainText(BUDI.nama);
  const daftar = await bff(halamanA, "GET", "/v1/corporate/participants");
  expect(daftar.teks).not.toContain("Agus Setiawan Uji");
  // Format salah dari server tampil per isian (1001).
  await isiFormulir(halamanA, { email: "", hp: "12345", induk: "" });
  await halamanA.getByRole("button", { name: "Simpan peserta" }).click();
  await expect(halamanA.getByText("Nomor HP harus diawali +62 atau 0 dan berisi 8 sampai 13 digit sesudahnya")).toBeVisible();
  await expect(halamanA.getByLabel("Nomor HP")).toHaveAttribute("aria-invalid", "true");
});

test("PE-4: cari nama, nomor induk karyawan, dan nomor HP; tanpa hasil = 'Tidak ada peserta yang cocok' (AC2)", async () => {
  await halamanA.goto(`${E2E.korporat()}/peserta`);
  const kotak = halamanA.getByRole("searchbox", { name: "Cari peserta" });
  const tabel = tabelPeserta(halamanA);
  await expect(tabel.getByRole("row")).toHaveCount(3);
  await kotak.fill("dewi");
  await expect(tabel.getByRole("row")).toHaveCount(2);
  await expect(tabel).toContainText(DEWI.nama);
  await kotak.fill("kry-001");
  await expect(tabel.getByRole("row")).toHaveCount(2);
  await expect(tabel).toContainText(BUDI.nama);
  await kotak.fill(DEWI.hp.slice(-4));
  await expect(tabel.getByRole("row")).toHaveCount(2);
  await expect(tabel).toContainText(DEWI.nama);
  await kotak.fill("tidak-ada-orang-ini");
  await expect(halamanA.getByRole("heading", { level: 2, name: "Tidak ada peserta yang cocok" })).toBeVisible();
  await halamanA.getByRole("button", { name: "Hapus pencarian" }).click();
  await expect(tabel.getByRole("row")).toHaveCount(3);
});

test("PE-5: detail memuat kontak lengkap tanpa cache (no-store, AC7); ubah nama tersimpan dan tampil di daftar (AC8)", async () => {
  const jawabDetail = halamanA.waitForResponse((r) => r.request().method() === "GET" && r.url().endsWith(`/participants/${idBudi}`));
  await tabelPeserta(halamanA).getByRole("link", { name: BUDI.nama }).click();
  await halamanA.waitForURL(new RegExp(`/peserta/${idBudi}$`));
  const r = await jawabDetail;
  expect(r.status()).toBe(200);
  expect(r.headers()["cache-control"]).toContain("no-store");
  await expect(halamanA.getByRole("heading", { level: 1 })).toHaveText(BUDI.nama);
  await expect(halamanA.locator("dl.kp-profil")).toContainText(BUDI.email);
  await expect(halamanA.locator("dl.kp-profil")).toContainText("17 Mei 1990");
  // Jejak halaman memuat nama peserta; di mode ubah ditambah "Ubah data" (KEPUTUSAN-1510).
  const jejak = halamanA.getByRole("navigation", { name: "Lokasi halaman" }).getByRole("listitem");
  await expect(jejak).toHaveText(["Peserta", BUDI.nama]);
  await halamanA.getByRole("button", { name: "Ubah data" }).click();
  await expect(jejak).toHaveText(["Peserta", BUDI.nama, "Ubah data"]);
  await expect(halamanA.getByRole("heading", { level: 1 })).toHaveText(`Ubah data ${BUDI.nama}`);
  await expect(halamanA.getByLabel("Nama lengkap")).toHaveValue(BUDI.nama);
  const kelompokTanggal = halamanA.getByRole("group", { name: "Tanggal lahir" });
  await expect(kelompokTanggal.getByLabel("Tanggal", { exact: true })).toHaveValue("17");
  await expect(kelompokTanggal.getByLabel("Bulan", { exact: true })).toHaveText("Mei");
  await expect(kelompokTanggal.getByLabel("Tahun", { exact: true })).toHaveValue(BUDI.lahir.slice(0, 4));
  await halamanA.getByLabel("Nama lengkap").fill(`${BUDI.nama} Wijaya`);
  await halamanA.getByRole("button", { name: "Simpan perubahan" }).click();
  await expect(halamanA.getByRole("heading", { level: 1 })).toHaveText(`${BUDI.nama} Wijaya`);
  await expect(halamanA.getByText("Perubahan data peserta disimpan.")).toBeVisible();
  BUDI.nama = `${BUDI.nama} Wijaya`;
  await halamanA.goto(`${E2E.korporat()}/peserta`);
  await expect(tabelPeserta(halamanA)).toContainText(BUDI.nama);
});

test("PE-6: negatif konflik versi: HR lain mengubah lebih dulu, simpan berdasarkan versi lama ditolak (409 3127) dan 'Muat ulang data' memuat data terbaru (AC9)", async () => {
  await halamanA.goto(`${E2E.korporat()}/peserta/${idBudi}`);
  await halamanA.getByRole("button", { name: "Ubah data" }).click();
  await expect(halamanA.getByLabel("Nama lengkap")).toHaveValue(BUDI.nama);
  // Perubahan lain atas peserta yang sama terjadi di antara buka dan simpan (versi naik).
  const sekarang = JSON.parse((await bff(halamanA, "GET", `/v1/corporate/participants/${idBudi}`)).teks) as {
    data: { version: number; full_name: string; email: string | null; phone: string | null; birth_date: string; employee_number: string | null };
  };
  const d = sekarang.data;
  const lain = await bff(halamanA, "PUT", `/v1/corporate/participants/${idBudi}`, {
    version: d.version,
    full_name: "Budi Diubah Rekan",
    email: d.email,
    phone: d.phone,
    birth_date: d.birth_date,
    employee_number: d.employee_number,
  });
  expect(lain.status).toBe(200);
  await halamanA.getByLabel("Nomor HP").fill("081200007788");
  await halamanA.getByRole("button", { name: "Simpan perubahan" }).click();
  const peringatan = halamanA.getByRole("alert").filter({ hasText: "Data sudah diubah HR lain" });
  await expect(peringatan).toContainText("Muat ulang untuk melihat data terbaru");
  await peringatan.getByRole("button", { name: "Muat ulang data" }).click();
  await expect(halamanA.getByRole("heading", { level: 1 })).toHaveText("Budi Diubah Rekan");
  await expect(halamanA.getByText("Data terbaru sudah dimuat.")).toBeVisible();
  // Perubahan yang ditolak tidak tersimpan.
  const sesudah = await bff(halamanA, "GET", `/v1/corporate/participants/${idBudi}`);
  expect(sesudah.teks).not.toContain("+6281200007788");
  BUDI.nama = "Budi Diubah Rekan";
});

test("PE-7: kiriman tambah ganda dengan ID yang sama hanya membuat satu peserta (201 lalu 200, AC13)", async () => {
  const id = uuidv7();
  const isian = { corporate_participant_id: id, full_name: "Eko Prasetyo Uji", email: emailAcak("peserta-eko"), birth_date: "1985-07-08" };
  const satu = await bff(halamanA, "POST", "/v1/corporate/participants", isian);
  const dua = await bff(halamanA, "POST", "/v1/corporate/participants", isian);
  expect(satu.status).toBe(201);
  expect(dua.status).toBe(200);
  await halamanA.goto(`${E2E.korporat()}/peserta`);
  await expect(tabelPeserta(halamanA).getByRole("row").filter({ hasText: "Eko Prasetyo Uji" })).toHaveCount(1);
});

test("PE-8: negatif isolasi: HR perusahaan lain mendapat 'Data tidak ditemukan' dan API 404 sama dengan ID acak; daftarnya kosong; email yang sama bukan ganda di perusahaan lain (AC5, AC11)", async () => {
  await halamanB.goto(`${E2E.korporat()}/peserta/${idBudi}`);
  await expect(halamanB.getByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeVisible();
  await expect(halamanB.locator("body")).not.toContainText(BUDI.nama);
  const r = await bff(halamanB, "GET", `/v1/corporate/participants/${idBudi}`);
  expect(r.status).toBe(404);
  expect(r.teks).not.toContain(BUDI.nama);
  const acak = await bff(halamanB, "GET", `/v1/corporate/participants/${uuidv7()}`);
  expect(rc(r.teks)).toBeDefined();
  expect(rc(r.teks)).toBe(rc(acak.teks));
  // Ubah dan hapus peserta perusahaan lain juga 404 tanpa efek.
  const ubah = await bff(halamanB, "PUT", `/v1/corporate/participants/${idBudi}`, {
    version: 1,
    full_name: "Penyusup",
    email: null,
    phone: "081200009999",
    birth_date: "1990-01-01",
    employee_number: null,
  });
  expect(ubah.status).toBe(404);
  const hapus = await bff(halamanB, "POST", `/v1/corporate/participants/${idBudi}/delete`, { delete_reason: "Uji isolasi" });
  expect(hapus.status).toBe(404);
  await halamanB.goto(`${E2E.korporat()}/peserta`);
  await expect(halamanB.getByRole("region", { name: "Belum ada peserta" })).toBeVisible();
  // Data yang sama di perusahaan lain tidak dianggap ganda (KEPUTUSAN-1420).
  await halamanB.goto(`${E2E.korporat()}/peserta/tambah`);
  await isiFormulir(halamanB, { nama: "Budi Santoso Uji", email: BUDI.email, lahir: BUDI.lahir, induk: BUDI.induk });
  await halamanB.getByRole("button", { name: "Simpan peserta" }).click();
  await expect(halamanB.getByRole("status").filter({ hasText: "Peserta disimpan" })).toBeVisible();
  await halamanA.goto(`${E2E.korporat()}/peserta/${idBudi}`);
  await expect(halamanA.getByRole("heading", { level: 1 })).toHaveText(BUDI.nama);
});

/** Cuplikan dialog untuk tinjauan visual (1440 dan 390); hanya bila E2E_CUPLIKAN_AC10 diisi (direktori lokal, data sintetis). */
async function fotoAc10(p: Page, nama: string): Promise<void> {
  const dir = process.env["E2E_CUPLIKAN_AC10"];
  if (dir === undefined || dir === "") return;
  // Di dalam image Playwright `system-ui` jatuh ke font tanpa huruf tebal; khusus cuplikan, pakai Liberation Sans.
  await p.addStyleTag({ content: '*{font-family:"Liberation Sans",Arial,sans-serif !important}' });
  for (const l of [
    { label: "desktop", width: 1440, height: 900 },
    { label: "ponsel", width: 390, height: 844 },
  ]) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await p.screenshot({ path: `${dir}/${nama}-${String(l.width)}.png` });
  }
  await p.setViewportSize({ width: 1440, height: 900 });
}

test("PE-9: hapus lewat dialog dengan alasan wajib: alasan kosong ditolak; sesudah dihapus peserta hilang dari daftar dan detailnya 404 (AC10, KEPUTUSAN-1453)", async () => {
  await halamanA.goto(`${E2E.korporat()}/peserta/${idBudi}`);
  const pemicu = halamanA.getByRole("button", { name: "Hapus peserta" });
  await pemicu.click();
  const dialog = halamanA.getByRole("alertdialog", { name: `Hapus ${BUDI.nama}?` });
  // Belum ada pesanan yang memuat Budi: dialog tidak menyebut angka (AC10).
  await expect(dialog).toContainText("Tidak ada pesanan aktif yang memuat peserta ini.");
  await halamanA.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  // Budi masuk tiga pesanan: dua aktif (Menunggu pembayaran, Terjadwal) dan satu Dibatalkan yang tidak dihitung
  // (KEPUTUSAN-1611); snapshot hanya milik perusahaannya.
  pesananBerisiPeserta(idBudi, "awaiting_payment");
  pesananBerisiPeserta(idBudi, "scheduled");
  pesananBerisiPeserta(idBudi, "cancelled");
  expect(jumlahSnapshotPeserta(idBudi)).toBe(3);
  await halamanA.reload();
  await pemicu.click();
  await expect(dialog).toContainText("Peserta ini ada di 2 pesanan aktif.");
  await expect(dialog).toContainText("Pesanan itu tidak berubah");
  await fotoAc10(halamanA, "dialog-hapus-peserta");
  const alasan = dialog.getByLabel("Alasan penghapusan");
  await expect(alasan).toBeFocused();
  await dialog.getByRole("button", { name: "Hapus peserta" }).click();
  await expect(dialog.getByText("Alasan hapus wajib diisi")).toBeVisible();
  // Escape membatalkan dan fokus kembali ke tombol pemicu.
  await halamanA.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(pemicu).toBeFocused();
  await pemicu.click();
  await alasan.fill("Karyawan sudah tidak bekerja di perusahaan");
  await dialog.getByRole("button", { name: "Hapus peserta" }).click();
  await halamanA.waitForURL(/\/peserta\?dihapus=1$/);
  await expect(halamanA.getByRole("status").filter({ hasText: "Peserta dihapus" })).toBeVisible();
  await expect(tabelPeserta(halamanA)).not.toContainText(BUDI.nama);
  await expect(tabelPeserta(halamanA)).toContainText(DEWI.nama);
  const r = await bff(halamanA, "GET", `/v1/corporate/participants/${idBudi}`);
  expect(r.status).toBe(404);
  // Snapshot pesanan tidak tersentuh hapus (AC10, ADR-004).
  expect(jumlahSnapshotPeserta(idBudi)).toBe(3);
  // Peserta perusahaan B dengan email yang sama tidak ikut terhapus.
  await halamanB.goto(`${E2E.korporat()}/peserta`);
  await expect(tabelPeserta(halamanB)).toContainText("Budi Santoso Uji");
});

/**
 * Tanggal lahir `YYYY-MM-DD` berjarak `tahun` tahun ditambah `hari` hari dari hari ini menurut WIB (acuan server,
 * KEPUTUSAN-1786). Batas uji sengaja tidak tepat di hari ulang tahun ke-18 (itu diuji di test Rust dan vitest), supaya
 * pergantian tanggal saat test berjalan tidak membalik hasil.
 */
function lahirRelatif(tahun: number, hari: number): string {
  const hariIni = new Intl.DateTimeFormat("en-CA", { timeZone: "Asia/Jakarta", year: "numeric", month: "2-digit", day: "2-digit" }).format(new Date());
  const [t = 0, b = 1, h = 1] = hariIni.split("-").map(Number);
  return new Date(Date.UTC(t - tahun, b - 1, h + hari)).toISOString().slice(0, 10);
}

test("PE-10: negatif usia di bawah 18 tahun (US-1918 AC4 = US-1907 AC13, KEPUTUSAN-1783/1786): ditolak di layar tanpa permintaan dan oleh server (tambah dan ubah); perusahaan lain = jawaban ID acak, isian sah 404; 18 tahun lebih diterima", async () => {
  const remaja = lahirRelatif(18, 30);
  const dewasa = lahirRelatif(18, -1);
  await halamanA.goto(`${E2E.korporat()}/peserta/tambah`);
  const kelompok = halamanA.getByRole("group", { name: "Tanggal lahir" });
  await expect(kelompok.getByText("Peserta harus berusia 18 tahun atau lebih.")).toBeVisible();
  let kiriman = 0;
  const hitung = (r: { url(): string; method(): string }) => {
    if (r.method() === "POST" && r.url().includes("/bff/v1/corporate/participants")) kiriman += 1;
  };
  halamanA.on("request", hitung);
  await isiFormulir(halamanA, { nama: "Rina Remaja Uji", email: emailAcak("peserta-rina"), lahir: remaja });
  await halamanA.getByRole("button", { name: "Simpan peserta" }).click();
  await expect(kelompok.getByText("Peserta di bawah 18 tahun belum dapat ditambahkan")).toBeVisible();
  await expect(kelompok.getByText("Peserta harus berusia 18 tahun atau lebih.")).toHaveCount(0);
  await expect(kelompok.getByLabel("Tahun", { exact: true })).toHaveAttribute("aria-invalid", "true");
  expect(kiriman).toBe(0);
  halamanA.off("request", hitung);
  await fotoAc10(halamanA, "tambah-peserta-di-bawah-18");

  // Server penentu akhir: kiriman langsung lewat BFF ditolak per field tanpa efek (bukan hanya layar).
  const galat = (teks: string) =>
    ((JSON.parse(teks) as { metadata?: { errors?: { field: string; code: string; message: string }[] } }).metadata?.errors ?? []).map(
      (e) => [e.field, e.code, e.message],
    );
  const idRina = uuidv7();
  const tambah = await bff(halamanA, "POST", "/v1/corporate/participants", {
    corporate_participant_id: idRina,
    full_name: "Rina Remaja Uji",
    email: emailAcak("peserta-rina2"),
    birth_date: remaja,
  });
  expect([tambah.status, rc(tambah.teks)]).toEqual([422, RC.dataTidakValid]);
  expect(galat(tambah.teks)).toEqual([["birth_date", "underage", "Peserta di bawah 18 tahun belum dapat ditambahkan"]]);
  expect(tambah.teks).not.toContain(remaja);
  expect((await bff(halamanA, "GET", `/v1/corporate/participants/${idRina}`)).status).toBe(404);

  // Ubah peserta tersimpan menjadi di bawah 18 tahun juga ditolak; datanya tidak berubah.
  const daftar = JSON.parse((await bff(halamanA, "GET", "/v1/corporate/participants?limit=100")).teks) as {
    data: { items: { corporate_participant_id: string; full_name: string }[] };
  };
  const idDewi = daftar.data.items.find((x) => x.full_name === DEWI.nama)?.corporate_participant_id ?? "";
  expect(idDewi).not.toBe("");
  const dewi = (
    JSON.parse((await bff(halamanA, "GET", `/v1/corporate/participants/${idDewi}`)).teks) as {
      data: { version: number; full_name: string; email: string | null; phone: string | null; birth_date: string; employee_number: string | null };
    }
  ).data;
  const ubahRemaja = {
    version: dewi.version,
    full_name: dewi.full_name,
    email: dewi.email,
    phone: dewi.phone,
    birth_date: remaja,
    employee_number: dewi.employee_number,
  };
  const ubah = await bff(halamanA, "PUT", `/v1/corporate/participants/${idDewi}`, ubahRemaja);
  expect([ubah.status, rc(ubah.teks)]).toEqual([422, RC.dataTidakValid]);
  expect(galat(ubah.teks).map(([f, c]) => [f, c])).toEqual([["birth_date", "underage"]]);
  const dewiSesudah = JSON.parse((await bff(halamanA, "GET", `/v1/corporate/participants/${idDewi}`)).teks) as {
    data: { version: number; birth_date: string };
  };
  expect([dewiSesudah.data.version, dewiSesudah.data.birth_date]).toEqual([dewi.version, DEWI.lahir]);

  // Isolasi (US-1904 AC3): HR perusahaan lain yang mengubah peserta A mendapat jawaban yang sama persis dengan ID acak
  // (validasi isian berjalan sebelum peserta dicari, jadi tidak menjadi oracle keberadaan), tanpa data A dan tanpa efek;
  // dengan isian sah keduanya 404.
  const asing = await bff(halamanB, "PUT", `/v1/corporate/participants/${idDewi}`, ubahRemaja);
  const acak = await bff(halamanB, "PUT", `/v1/corporate/participants/${uuidv7()}`, ubahRemaja);
  expect([asing.status, rc(asing.teks), galat(asing.teks)]).toEqual([acak.status, rc(acak.teks), galat(acak.teks)]);
  expect(asing.teks).not.toContain(DEWI.nama);
  const sahAsing = await bff(halamanB, "PUT", `/v1/corporate/participants/${idDewi}`, { ...ubahRemaja, birth_date: dewasa });
  expect([sahAsing.status, rc(sahAsing.teks)]).toEqual([404, RC.tidakDitemukan]);
  const dewiAkhir = JSON.parse((await bff(halamanA, "GET", `/v1/corporate/participants/${idDewi}`)).teks) as {
    data: { version: number; birth_date: string };
  };
  expect([dewiAkhir.data.version, dewiAkhir.data.birth_date]).toEqual([dewi.version, DEWI.lahir]);

  // 18 tahun lebih sehari diterima lewat formulir yang sama.
  await halamanA.goto(`${E2E.korporat()}/peserta/tambah`);
  await isiFormulir(halamanA, { nama: "Sinta Dewasa Uji", email: emailAcak("peserta-sinta"), lahir: dewasa });
  await halamanA.getByRole("button", { name: "Simpan peserta" }).click();
  await expect(halamanA.getByRole("status").filter({ hasText: "Peserta disimpan" })).toContainText("Sinta Dewasa Uji sudah masuk daftar peserta.");
});
