// CR-047: uji ujung ke ujung "Pesan layanan" korporat di peramban sungguhan, dari sisi HR (US-1905 bagian katalog,
// US-1906 AC1-AC4; KEPUTUSAN-1310/1311 margin default; KEPUTUSAN-1360 s.d. KEPUTUSAN-1369).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh korporat-pesan.spec.ts` (stack sekali pakai yang sama dengan
// korporat-cr021.spec.ts; KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Skenario berurutan dan berbagi
// keadaan (dua perusahaan Aktif, dua paket katalog, satu pesanan), mode serial.
//
// CR-051 P4: pesanan dibuat lewat wizard empat langkah (Paket, Lokasi, Peserta, Ringkasan); jumlah peserta tidak diketik,
// dihitung server dari grup (fixture grup dan peserta sintetis lewat SQL, lib/peserta-pesanan.ts). Negatif tambahan: grup
// di atas maksimal paket, grup perusahaan lain (404), anggota grup bertambah di tengah wizard (3131), tab peserta pesanan
// perusahaan lain (404).
//
// CR-051 P6 (US-1920): PS-6 membatalkan pesanan yang sama lewat dialog (pesanan dan invoice Dibatalkan, ulangan tanpa
// efek, HR perusahaan lain 404), PS-7 membuka wizard pesanan pengganti berisi isian pesanan itu. Cuplikan tinjauan visual
// hanya bila E2E_CUPLIKAN_BATAL=<direktori lokal> diisi.
// US-1908: PS-8 memeriksa status undangan per peserta di tab Peserta pesanan baru (dibuat lewat API), kirim undangan oleh
// HR sesudah lunas (fixture transisi sistem), isolasi HR lain, dan E-18 bertenant. Pengiriman email sungguhan diuji di
// apps/rs-backend/tests/corporate_invitations.rs (pengirim tiruan). Cuplikan bila E2E_CUPLIKAN_UNDANGAN diisi.
// TD-573: PS-4 memeriksa nomor pesanan PK-YYMMDD-XXXXXX di layar dibuat, detail, dan daftar, serta tidak bocor ke HR
// perusahaan lain lewat BFF. Cuplikan bila E2E_CUPLIKAN_NOMOR diisi. TD-853: daftar di ponsel 390 px tanpa gulir samping.
//
// Fixture (lib/katalog.ts): dua rekanan Aktif dengan jenis layanan kena PPN dan harga berlaku, satu DENGAN aturan margin
// (10%), satu TANPA (margin default 5%), serta tarif PPN berlaku, dibuat lewat SQL superuser database uji (pola
// KEPUTUSAN-970/974/976). Akun HR dan Verifikator lewat alur yang sama dengan korporat-pemulihan.spec.ts. Kode WhatsApp
// tetap, password, dan rekening uji hanya di memori proses atau lingkungan proses; tidak dicetak, tidak di argumen proses.
//
// Angka acuan (AB-11a pembulatan setengah ke atas per peserta; tarif uji 10%): harga rekanan Rp10.010, margin default 5%
// = 500,5 dibulatkan 501, harga per peserta Rp10.511; margin 10% = 1.001, harga Rp11.011. Pesanan 4 peserta: subtotal
// Rp42.044; PPN dihitung per pihak (rekanan 40.040 x 10% = 4.004, Ruang Sehat 2.004 x 10% = 200,4 menjadi 200) = Rp4.204;
// total Rp46.248 (angka yang sama dengan test integrasi corporate_order_confirm).

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import {
  LABEL_DOKUMEN,
  aktivasiDariEmail,
  dataPerusahaan,
  daftarPerusahaan,
  jeda,
  masuk,
  masukPertama,
  unggahDokumen,
  type DataPerusahaan,
} from "./lib/alur.ts";
import { RC } from "../packages/api-client/src/amplop.ts";
import { bff, rc } from "./lib/bff.ts";
import { buatAdmin, emailAcak, passwordAcak, sql } from "./lib/fixture.ts";
import { bulatSetengahKeAtas, buatPaket, pasangTarifPpn, rupiah, type PaketUji } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru, type Akun } from "./lib/mfa.ts";
import { buatGrupPeserta, jumlahTerpilih, pilihGrup, tambahAnggota, type GrupUji } from "./lib/peserta-pesanan.ts";

test.describe.configure({ mode: "serial" });

const TARIF_PPN_BP = 1_000;
const HARGA_REKANAN = 10_010;
const MARGIN_ATURAN_BP = 1_000;
const MARGIN_DEFAULT_BP = 500;
const PESERTA = 4;
const TEKS_SYARAT = "Saya menyetujui syarat dan ketentuan pemesanan layanan korporat Ruang Sehat.";
const TOMBOL_KONFIRMASI = "Konfirmasi pesanan dan terbitkan invoice";
const PESAN_WAJIB_SETUJU = "Centang persetujuan syarat pemesanan untuk melanjutkan konfirmasi.";
/** Jatuh tempo bawaan invoice (hari kalender, KEPUTUSAN-1322; `CORPORATE_INVOICE_PAYMENT_TERM_DAYS` tidak diset). */
const JANGKA_BAYAR_HARI = 14;
const BULAN = [
  "Januari",
  "Februari",
  "Maret",
  "April",
  "Mei",
  "Juni",
  "Juli",
  "Agustus",
  "September",
  "Oktober",
  "November",
  "Desember",
];

/** Tanggal kalender WIB (`YYYY-MM-DD`) pada saat `t`. */
function tanggalWib(t: Date): string {
  return t.toLocaleDateString("en-CA", { timeZone: "Asia/Jakarta" });
}

/** `YYYY-MM-DD` ditambah `hari` hari kalender. */
function tambahHari(tanggal: string, hari: number): string {
  const [y, m, d] = tanggal.split("-").map(Number);
  return new Date(Date.UTC(y ?? 0, (m ?? 1) - 1, (d ?? 1) + hari)).toISOString().slice(0, 10);
}

/** `2026-12-20` menjadi `20 Desember 2026` (tampilan web korporat). */
function teksTanggal(tanggal: string): string {
  const [y, m, d] = tanggal.split("-").map(Number);
  return `${String(d)} ${BULAN[(m ?? 1) - 1] ?? "?"} ${String(y)}`;
}

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let perusahaanA: DataPerusahaan;
let perusahaanB: DataPerusahaan;
let hrA: Akun;
let hrB: Akun;
let hrA2: Akun;
let paketAturan: PaketUji;
let paketDefault: PaketUji;
let halamanA: Page;
let halamanB: Page;
let idPesanan = "";
/** Grup peserta sintetis (CR-051 P4): Inti 2 orang, Lain 1 orang + 1 orang Inti, Besar = maksimal paket + 1, Cadangan 1
 * orang (ditambahkan ke Inti di tengah wizard), dan grup milik perusahaan B. */
let grupInti: GrupUji;
let grupLain: GrupUji;
let grupBesar: GrupUji;
let pesertaTambahan: GrupUji;
let grupB: GrupUji;
let nomorInvoice = "";
/** Nomor pesanan PK-YYMMDD-XXXXXX pesanan PS-4 (TD-573, KEPUTUSAN-1883). */
let nomorPesanan = "";

/** Konteks peramban baru per aktor. `bypassCSP` hanya untuk unggah dokumen (object storage uji http, TD-190). */
async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

/** Perusahaan Aktif dengan satu HR yang sudah masuk (persiapan, bukan skenario; alurnya diuji di korporat-cr021). */
async function perusahaanAktif(
  browser: Browser,
  verifikator: Page,
  huruf: string,
): Promise<{ data: DataPerusahaan; hr: Akun; halaman: Page }> {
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
  return { data, hr, halaman: p };
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(900_000);
  pasangTarifPpn(TARIF_PPN_BP);
  paketAturan = buatPaket({
    awalan: "Margin",
    hargaRekanan: HARGA_REKANAN,
    marginBp: MARGIN_ATURAN_BP,
    min: 1,
    maks: 50,
    onsite: false,
  });
  paketDefault = buatPaket({
    awalan: "Default",
    hargaRekanan: HARGA_REKANAN,
    marginBp: null,
    min: 1,
    maks: 50,
    onsite: true,
  });

  const verifikator = await buatAdmin("verifikator-pesan", ["verifier"]);
  const vp = await konteksBaru(browser);
  await masuk(vp, E2E.backoffice(), verifikator.akun);
  const a = await perusahaanAktif(browser, vp, "P");
  perusahaanA = a.data;
  hrA = a.hr;
  halamanA = a.halaman;
  // HR kedua perusahaan A (aktif): penerima email invoice adalah SEMUA HR aktif (KEPUTUSAN-1291).
  hrA2 = akunBaru(emailAcak("hr-p2"), passwordAcak());
  await halamanA.goto(`${E2E.korporat()}/kelola-hr`);
  await halamanA.getByRole("button", { name: "Undang rekan HR" }).click();
  await halamanA.getByLabel("Email HR yang diundang").fill(hrA2.email);
  await halamanA.getByRole("button", { name: "Kirim undangan" }).click();
  await expect(halamanA.locator(".rs-alert__title", { hasText: "Undangan diproses" })).toBeVisible();
  const p2 = await konteksBaru(browser);
  await aktivasiDariEmail(p2, hrA2, emailTerpakai);
  await masukPertama(p2, E2E.korporat(), hrA2);
  const b = await perusahaanAktif(browser, vp, "Q");
  perusahaanB = b.data;
  hrB = b.hr;
  halamanB = b.halaman;
  expect(hrA.email).not.toBe(hrB.email);
  expect(perusahaanA.nib).not.toBe(perusahaanB.nib);
  grupInti = buatGrupPeserta(perusahaanA.nib, hrA.email, "Inti E2E", 2);
  grupLain = buatGrupPeserta(perusahaanA.nib, hrA.email, "Lain E2E", 1);
  tambahAnggota(grupLain.id, grupInti.peserta[0] ?? "");
  grupBesar = buatGrupPeserta(perusahaanA.nib, hrA.email, "Besar E2E", paketDefault.maks + 1);
  pesertaTambahan = buatGrupPeserta(perusahaanA.nib, hrA.email, "Cadangan E2E", 1);
  grupB = buatGrupPeserta(perusahaanB.nib, hrB.email, "Rahasia B E2E", 2);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

/** Kartu paket katalog (KartuPaket, gaya OTA) dari nama layanan paket. */
function barisKatalog(p: Page, paket: PaketUji) {
  return p.getByRole("article").filter({ hasText: paket.namaLayanan });
}

test("PS-1: katalog menampilkan dua paket dengan harga hitungan server; margin default 5% = harga rekanan + pembulatan setengah ke atas (US-1905 AC1-AC2, KEPUTUSAN-1310/1311)", async () => {
  await halamanA.goto(`${E2E.korporat()}/katalog`);
  await expect(halamanA.getByRole("heading", { level: 1, name: "Katalog layanan" })).toBeVisible();
  const hargaDefault = HARGA_REKANAN + bulatSetengahKeAtas(HARGA_REKANAN * MARGIN_DEFAULT_BP, 10_000);
  const hargaAturan = HARGA_REKANAN + bulatSetengahKeAtas(HARGA_REKANAN * MARGIN_ATURAN_BP, 10_000);
  expect(hargaDefault).toBe(10_511);
  expect(hargaAturan).toBe(11_011);
  const d = barisKatalog(halamanA, paketDefault);
  const m = barisKatalog(halamanA, paketAturan);
  await expect(d).toBeVisible();
  await expect(m).toBeVisible();
  await expect(d).toContainText(paketDefault.namaRekanan);
  await expect(d).toContainText(rupiah(hargaDefault));
  await expect(m).toContainText(rupiah(hargaAturan));
  // Harga dan margin rekanan tidak pernah sampai ke layar (AB-13); hanya satu angka per peserta.
  await expect(d).not.toContainText(rupiah(HARGA_REKANAN));
  await expect(m).not.toContainText(rupiah(HARGA_REKANAN));
  await expect(halamanA.getByRole("link", { name: `Pilih layanan ${paketDefault.namaLayanan} di ${paketDefault.namaRekanan}` })).toBeVisible();
  // Perusahaan lain melihat katalog yang sama (katalog bukan data tenant).
  await halamanB.goto(`${E2E.korporat()}/katalog`);
  await expect(barisKatalog(halamanB, paketDefault)).toContainText(rupiah(hargaDefault));
});

test("PS-1b: Super Admin mengubah harga dan mencabut layanan lewat Backoffice, rekanan dinonaktifkan: katalog HR langsung mengikuti, paket tercabut dan rekanan nonaktif tidak tampil di layar maupun API (US-1905 AC3, AC5 revisi KEPUTUSAN-547, KU-04)", async ({ browser }) => {
  // Paket khusus skenario ini; paket PS-1 (paketDefault, paketAturan) tidak disentuh karena dipakai skenario sesudahnya.
  const paketUbah = buatPaket({ awalan: "Ubah", hargaRekanan: HARGA_REKANAN, marginBp: null, min: 1, maks: 50, onsite: false });
  const paketCabut = buatPaket({ awalan: "Cabut", hargaRekanan: HARGA_REKANAN, marginBp: null, min: 1, maks: 50, onsite: false });
  const hargaAwal = HARGA_REKANAN + bulatSetengahKeAtas(HARGA_REKANAN * MARGIN_DEFAULT_BP, 10_000);
  await halamanA.goto(`${E2E.korporat()}/katalog`);
  await expect(barisKatalog(halamanA, paketUbah)).toContainText(rupiah(hargaAwal));
  await expect(barisKatalog(halamanA, paketCabut)).toBeVisible();

  const superAdmin = await buatAdmin("super-admin-katalog", ["super_admin"]);
  const bo = await konteksBaru(browser);
  await masuk(bo, E2E.backoffice(), superAdmin.akun);
  await bo.goto(`${E2E.backoffice()}/rekanan-layanan`);

  // Harga rekanan baru per peserta (AC5 revisi: diisi staf lewat Backoffice): HR melihat harga hitungan server baru.
  const hargaRekananBaru = 20_000;
  const hargaBaru = hargaRekananBaru + bulatSetengahKeAtas(hargaRekananBaru * MARGIN_DEFAULT_BP, 10_000);
  expect(hargaBaru).toBe(21_000);
  await bo.getByLabel("Rekanan", { exact: true }).selectOption({ label: `${paketUbah.namaRekanan} (Jakarta Selatan)` });
  await expect(bo.getByRole("table", { name: `Layanan ${paketUbah.namaRekanan}` })).toBeVisible();
  await bo.getByRole("button", { name: `Ubah harga ${paketUbah.namaLayanan}` }).click();
  await bo.getByLabel("Harga rekanan per peserta (Rupiah)").fill(String(hargaRekananBaru));
  await bo.getByRole("button", { name: "Simpan layanan" }).click();
  await expect(bo.getByText("Layanan tersimpan dengan harga rekanan Rp20.000.")).toBeVisible();
  await halamanA.goto(`${E2E.korporat()}/katalog`);
  await expect(barisKatalog(halamanA, paketUbah)).toContainText(rupiah(hargaBaru));
  await expect(barisKatalog(halamanA, paketUbah)).not.toContainText(rupiah(hargaAwal));
  await expect(barisKatalog(halamanA, paketUbah)).not.toContainText(rupiah(hargaRekananBaru));

  // Cabut layanan (hapus lunak pilihan layanan rekanan) wajib beralasan; sesudahnya paket hilang dari katalog HR.
  await bo.getByLabel("Rekanan", { exact: true }).selectOption({ label: `${paketCabut.namaRekanan} (Jakarta Selatan)` });
  await expect(bo.getByRole("table", { name: `Layanan ${paketCabut.namaRekanan}` })).toBeVisible();
  await bo.getByRole("button", { name: `Cabut ${paketCabut.namaLayanan}` }).click();
  const dialog = bo.getByRole("alertdialog");
  await dialog.getByLabel(/Alasan/).fill("Rekanan berhenti melayani paket ini (uji E2E)");
  await dialog.getByRole("button", { name: "Cabut layanan" }).click();
  await expect(bo.getByText("Layanan dicabut dan tidak lagi tampil di katalog.")).toBeVisible();

  // Rekanan nonaktif (pengelolaan status rekanan bukan cakupan uji ini; diubah lewat superuser database uji).
  sql(
    E2E.dbSuperuser(),
    `UPDATE app.partner SET lifecycle_status = 'inactive'
       WHERE id = (SELECT partner_id FROM app.partner_service_offer WHERE id = :'penawaran');`,
    { penawaran: paketUbah.idPaket },
  );

  await halamanA.goto(`${E2E.korporat()}/katalog`);
  await expect(barisKatalog(halamanA, paketDefault)).toBeVisible();
  await expect(barisKatalog(halamanA, paketCabut)).toHaveCount(0);
  await expect(barisKatalog(halamanA, paketUbah)).toHaveCount(0);
  const r = await bff(halamanA, "GET", "/v1/corporate/catalog");
  expect(r.status, r.teks).toBe(200);
  for (const hilang of [paketCabut.namaLayanan, paketCabut.namaRekanan, paketUbah.namaLayanan, paketUbah.namaRekanan]) {
    expect(r.teks).not.toContain(hilang);
  }
  expect(r.teks).toContain(paketDefault.namaLayanan);
});

test("PS-2: 'Pilih layanan' membuka wizard di langkah 2; grup di atas maksimal paket ditandai dan tidak dapat lanjut ke ringkasan, tanpa pesanan (US-1906 AC1a, AC1e, CR-051 U-8a)", async () => {
  await halamanA.goto(`${E2E.korporat()}/katalog`);
  await halamanA.getByRole("link", { name: `Pilih layanan ${paketDefault.namaLayanan} di ${paketDefault.namaRekanan}` }).click();
  await halamanA.waitForURL(/\/pesanan\/baru\?paket=/);
  await expect(halamanA.getByRole("heading", { level: 1, name: "Buat pesanan" })).toBeVisible();
  await expect(halamanA.getByRole("heading", { level: 2, name: "Lokasi pelaksanaan" })).toBeVisible();
  await expect(halamanA.locator('[aria-current="step"]')).toContainText("Lokasi");
  await expect(halamanA.getByRole("complementary", { name: "Ringkasan pesanan" })).toContainText(paketDefault.namaLayanan);
  await halamanA.getByRole("button", { name: "Lanjut ke peserta" }).click();
  await expect(halamanA.getByRole("heading", { level: 2, name: "Peserta" })).toBeVisible();
  // Bawaan "Semua peserta" (U-13): semua peserta aktif perusahaan A, termasuk grup besar.
  await expect(halamanA.getByRole("radio", { name: /Semua peserta/ })).toBeChecked();
  const semua = grupBesar.peserta.length + grupInti.peserta.length + grupLain.peserta.length + pesertaTambahan.peserta.length;
  await expect(jumlahTerpilih(halamanA)).toHaveText(String(semua));
  await pilihGrup(halamanA, [grupBesar.nama]);
  await expect(jumlahTerpilih(halamanA)).toHaveText(String(paketDefault.maks + 1));
  await expect(halamanA.locator(".kp-jumlah-terpilih")).toContainText("Melebihi maksimum layanan");
  await halamanA.getByRole("button", { name: "Lanjut ke ringkasan" }).click();
  await expect(halamanA.getByText("Jumlah peserta melebihi maksimum layanan.", { exact: false })).toBeVisible();
  await expect(halamanA.getByRole("heading", { level: 2, name: "Ringkasan dan konfirmasi" })).toHaveCount(0);
  const daftar = await bff(halamanA, "GET", "/v1/corporate/orders");
  expect(daftar.status).toBe(200);
  expect(daftar.teks).not.toContain(paketDefault.namaLayanan);
});

test("PS-2b: grup perusahaan lain tidak dapat dipakai: pratinjau dan ringkasan 404 tanpa nama grup atau peserta perusahaan lain; grup B tidak tampil di wizard A (US-1906 AC1c, KU-03)", async () => {
  await expect(halamanA.getByRole("checkbox", { name: new RegExp(`^${grupB.nama}`) })).toHaveCount(0);
  const pratinjau = await bff(halamanA, "POST", "/v1/corporate/order-participant-previews", {
    catalog_item_id: paketDefault.idPaket,
    participant_group_ids: [grupB.id],
  });
  expect(pratinjau.status).toBe(404);
  expect(pratinjau.teks).not.toContain(grupB.nama);
  const campur = await bff(halamanA, "POST", "/v1/corporate/order-quotes", {
    catalog_item_id: paketDefault.idPaket,
    location_kind: "partner_site",
    participant_group_ids: [grupInti.id, grupB.id],
    participant_set_version: "0".repeat(64),
  });
  expect(campur.status).toBe(404);
  expect(campur.teks).not.toContain(grupB.nama);
  // Pemilik grup tetap dapat memakainya (pembanding positif).
  const milikB = await bff(halamanB, "POST", "/v1/corporate/order-participant-previews", {
    catalog_item_id: paketDefault.idPaket,
    participant_group_ids: [grupB.id],
  });
  expect(milikB.status).toBe(200);
});

test("PS-3: dua grup dengan satu orang yang sama dihitung sekali dengan grup asal; lokasi on-site; ringkasan tanpa centang syarat ditolak di layar (US-1906 AC1b, AC3, KEPUTUSAN-168, KEPUTUSAN-1440)", async () => {
  await pilihGrup(halamanA, [grupInti.nama, grupLain.nama]);
  await expect(jumlahTerpilih(halamanA)).toHaveText(String(PESERTA - 1));
  const tabel = halamanA.getByRole("table", { name: "Pratinjau peserta pesanan" });
  const bersama = tabel.getByRole("row").filter({ hasText: `Peserta ${grupInti.nama} 1` });
  await expect(bersama).toContainText(grupInti.nama);
  await expect(bersama).toContainText(grupLain.nama);
  // Kontak tersamar (KEPUTUSAN-1422): tidak ada email lengkap peserta di halaman.
  expect(await tabel.innerText()).not.toMatch(/e2e-[0-9a-f]{32}@/);
  await halamanA.getByRole("button", { name: "Kembali" }).click();
  await halamanA.getByLabel(/Di kantor perusahaan/).check();
  await halamanA.getByLabel("Alamat pelaksanaan").fill("Jl. Kantor Sintetis No. 7, Jakarta");
  await halamanA.getByRole("button", { name: "Lanjut ke peserta" }).click();
  // Isian tetap saat kembali (U-8a): dua grup masih terpilih.
  await expect(halamanA.getByRole("checkbox", { name: new RegExp(`^${grupInti.nama}`) })).toBeChecked();
  await expect(jumlahTerpilih(halamanA)).toHaveText(String(PESERTA - 1));
  await halamanA.getByRole("button", { name: "Lanjut ke ringkasan" }).click();
  await expect(halamanA.getByRole("heading", { level: 2, name: "Ringkasan dan konfirmasi" })).toBeVisible();
  const harga = halamanA.getByRole("table", { name: "Rincian harga pesanan" });
  await expect(harga.getByRole("row", { name: /^Jumlah ditagih/ })).toContainText(`${String(PESERTA - 1)} orang`);
  await expect(halamanA.locator(".kp-wizard__utama").getByRole("definition").filter({ hasText: "Jl. Kantor Sintetis No. 7, Jakarta" })).toBeVisible();
  expect(await halamanA.locator("body").innerText()).not.toMatch(/margin/i);
  const konfirmasi = halamanA.getByRole("button", { name: TOMBOL_KONFIRMASI });
  const syarat = halamanA.getByLabel(TEKS_SYARAT);
  await expect(konfirmasi).toBeEnabled();
  const url = halamanA.url();
  await konfirmasi.click();
  await expect(halamanA.getByText(PESAN_WAJIB_SETUJU)).toBeVisible();
  await expect(syarat).toBeFocused();
  await expect(syarat).toHaveAttribute("aria-invalid", "true");
  expect(halamanA.url()).toBe(url);
});

test("PS-3b: anggota grup bertambah di tengah wizard: konfirmasi ditolak 'daftar peserta berubah' tanpa pesanan, pratinjau terbaru tampil, ringkasan baru memakai jumlah terbaru (US-1906 AC4, KEPUTUSAN-1423)", async () => {
  tambahAnggota(grupInti.id, pesertaTambahan.peserta[0] ?? "");
  await halamanA.getByLabel(TEKS_SYARAT).check();
  await halamanA.getByRole("button", { name: TOMBOL_KONFIRMASI }).click();
  await expect(halamanA.getByRole("heading", { level: 2, name: "Peserta" })).toBeVisible();
  await expect(halamanA.getByText("Daftar peserta berubah", { exact: true })).toBeVisible();
  await expect(jumlahTerpilih(halamanA)).toHaveText(String(PESERTA));
  const daftar = await bff(halamanA, "GET", "/v1/corporate/orders");
  expect(daftar.teks).not.toContain(paketDefault.namaLayanan);
  await halamanA.getByRole("button", { name: "Lanjut ke ringkasan" }).click();
  await expect(halamanA.getByRole("heading", { level: 2, name: "Ringkasan dan konfirmasi" })).toBeVisible();
  const tabel = halamanA.getByRole("table", { name: "Rincian harga pesanan" });
  await expect(tabel.getByRole("row", { name: /^Harga per peserta/ })).toContainText("Rp10.511");
  await expect(tabel.getByRole("row", { name: /^Jumlah ditagih/ })).toContainText("4 orang");
  await expect(tabel.getByRole("row", { name: /^Subtotal/ })).toContainText("Rp42.044");
  // CR-057 Paket 1B (US-1906 AC1 Q3 = A): ringkasan merinci harga klinik + biaya platform dan PPN per pihak seperti invoice.
  await expect(tabel.getByRole("row", { name: /^Harga layanan klinik per peserta/ })).toContainText("Rp10.010");
  await expect(tabel.getByRole("row", { name: /^Biaya platform Ruang Sehat per peserta/ })).toContainText("Rp501");
  await expect(tabel.getByRole("row", { name: /^PPN klinik \(10%\)/ })).toContainText("Rp4.004");
  await expect(tabel.getByRole("row", { name: /^PPN Ruang Sehat \(10%\)/ })).toContainText("Rp200");
  await expect(tabel.getByRole("row", { name: /^Total/ })).toContainText("Rp46.248");
  await expect(halamanA.getByText(paketDefault.namaRekanan, { exact: true }).first()).toBeVisible();
  await halamanA.getByLabel(TEKS_SYARAT).check();
  await expect(halamanA.getByText(PESAN_WAJIB_SETUJU)).toHaveCount(0);
});

test("PS-4: konfirmasi menerbitkan pesanan berstatus Menunggu pembayaran dengan harga terkunci dan invoice IV-YYMMDD-XXXXXX berjatuh tempo 14 hari (WIB); daftar /pesanan memuatnya (US-1906 AC2, AC4, AB-81, KEPUTUSAN-1320/1322)", async () => {
  const sebelum = tanggalWib(new Date());
  await halamanA.getByRole("button", { name: TOMBOL_KONFIRMASI }).click();
  // Pesanan baru membuka layar KR-24 (CR-047 Paket 5b, TD-382; isinya diuji korporat-tagihan.spec.ts TG-1), lalu detail.
  await halamanA.waitForURL(/\/pesanan\/[0-9a-f-]{36}\/dibuat$/);
  await expect(halamanA.getByRole("heading", { level: 1, name: "Pesanan dibuat dan invoice terbit" })).toBeVisible();
  // TD-573: nomor pesanan PK-YYMMDD-XXXXXX terbit bersama pesanan, bertanggal WIB saat konfirmasi.
  nomorPesanan = (await halamanA.locator("dt", { hasText: "Nomor pesanan" }).locator("xpath=following-sibling::dd[1]").innerText()).trim();
  expect(nomorPesanan).toMatch(/^PK-\d{6}-[0-9A-HJKMNP-TV-Z]{6}$/);
  expect([sebelum, tanggalWib(new Date())].map((t) => t.slice(2).replaceAll("-", ""))).toContain(nomorPesanan.slice(3, 9));
  await foto(halamanA, "ps-4-dibuat", "E2E_CUPLIKAN_NOMOR");
  await halamanA.getByRole("link", { name: "Lihat detail pesanan" }).click();
  await halamanA.waitForURL(/\/pesanan\/[0-9a-f-]{36}$/);
  idPesanan = new URL(halamanA.url()).pathname.split("/").pop() ?? "";
  expect(idPesanan).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}$/);
  await expect(halamanA.getByRole("heading", { level: 1, name: paketDefault.namaLayanan })).toBeVisible();
  await expect(halamanA.locator(".rs-page-header")).toContainText(`Nomor pesanan ${nomorPesanan}`);
  await foto(halamanA, "ps-4-detail", "E2E_CUPLIKAN_NOMOR");
  await expect(halamanA.locator(".kp-baris-status")).toContainText("Menunggu pembayaran");
  const tabel = halamanA.getByRole("table").filter({ hasText: "Harga per peserta" });
  await expect(tabel.getByRole("row", { name: /^Harga per peserta/ })).toContainText("Rp10.511");
  await expect(tabel.getByRole("row", { name: /^Pajak PPN \(10%\)/ })).toContainText("Rp4.204");
  await expect(tabel.getByRole("row", { name: /^Total/ })).toContainText("Rp46.248");
  await expect(halamanA.getByRole("list", { name: "Riwayat status pesanan" })).toContainText("Menunggu pembayaran");

  // Invoice: nomor IV-YYMMDD-XXXXXX (tanggal terbit WIB, alfabet 32 karakter), status Terbit, jatuh tempo = terbit + 14
  // hari kalender, total sama dengan harga terkunci.
  await expect(halamanA.getByRole("heading", { level: 2, name: "Invoice" })).toBeVisible();
  const nomorEl = halamanA.getByText(/^IV-\d{6}-[0-9A-HJKMNP-TV-Z]{6}$/);
  await expect(nomorEl).toHaveCount(1);
  nomorInvoice = (await nomorEl.innerText()).trim();
  const sesudah = tanggalWib(new Date());
  const yymmdd = nomorInvoice.slice(3, 9);
  const terbit = [sebelum, sesudah].find((t) => t.slice(2).replaceAll("-", "") === yymmdd);
  expect(terbit, "tanggal pada nomor invoice = tanggal WIB saat konfirmasi").toBeDefined();
  const dl = halamanA.locator("dl.kp-profil").filter({ hasText: "Nomor invoice" });
  await expect(dl.locator("dt", { hasText: "Status invoice" }).locator("xpath=following-sibling::dd[1]")).toContainText("Terbit");
  await expect(dl.locator("dt", { hasText: "Tanggal terbit" }).locator("xpath=following-sibling::dd[1]")).toHaveText(
    teksTanggal(terbit ?? ""),
  );
  await expect(dl.locator("dt", { hasText: "Jatuh tempo" }).locator("xpath=following-sibling::dd[1]")).toHaveText(
    teksTanggal(tambahHari(terbit ?? "", JANGKA_BAYAR_HARI)),
  );
  await expect(dl.locator("dt", { hasText: "Total tagihan" }).locator("xpath=following-sibling::dd[1]")).toHaveText("Rp46.248");
  // Rekening dan nomor rekening tidak tampil di halaman ini (invoice lengkap di Paket 5b).
  expect(await halamanA.locator("body").innerText()).not.toContain("0000000000");

  // Harga terkunci tidak berubah walau dibaca ulang dari server (AB-81), nomor invoice tetap.
  await halamanA.reload();
  await expect(halamanA.getByRole("row", { name: /^Total/ })).toContainText("Rp46.248");
  await expect(halamanA.getByText(nomorInvoice, { exact: true })).toHaveCount(1);

  await halamanA.goto(`${E2E.korporat()}/pesanan`);
  const baris = halamanA.getByRole("row").filter({ hasText: paketDefault.namaLayanan });
  await expect(baris).toHaveCount(1);
  await expect(baris).toContainText(paketDefault.namaRekanan);
  await expect(baris).toContainText("4 orang");
  await expect(baris).toContainText("Menunggu pembayaran");
  await expect(baris).toContainText("On-site");
  // TD-573: kolom pertama = nomor pesanan yang menaut ke detail; HR perusahaan lain tidak menerimanya lewat BFF.
  await expect(baris.getByRole("link", { name: nomorPesanan })).toHaveAttribute("href", `/pesanan/${idPesanan}`);
  await foto(halamanA, "ps-4-daftar", "E2E_CUPLIKAN_NOMOR");
  // TD-853: di ponsel 390 px status pesanan terlihat tanpa gulir menyamping (pola Beranda); nomor dan peserta di bawah
  // nama layanan, dan tautan nama layanan membuka detail yang sama.
  await halamanA.setViewportSize({ width: 390, height: 844 });
  const barisPonsel = halamanA.getByRole("row").filter({ hasText: paketDefault.namaLayanan });
  const ponsel = barisPonsel.locator(".kp-pesanan-ponsel");
  await expect(ponsel).toBeVisible();
  await expect(ponsel).toContainText(nomorPesanan);
  await expect(ponsel).toContainText("4 orang");
  const lencana = ponsel.locator(".rs-badge");
  await expect(lencana).toContainText("Menunggu pembayaran");
  await expect(lencana).toBeInViewport({ ratio: 1 });
  await expect(halamanA.getByRole("columnheader", { name: "Status pesanan" })).toBeHidden();
  const lebar = await halamanA.locator(".kp-daftar-pesanan").evaluate((t) => {
    const w = t.parentElement;
    return { gulir: w === null ? 0 : w.scrollWidth - w.clientWidth, halaman: document.documentElement.scrollWidth };
  });
  expect(lebar.gulir).toBeLessThanOrEqual(0);
  expect(lebar.halaman).toBeLessThanOrEqual(390);
  await expect(barisPonsel.getByRole("link")).toHaveCount(1);
  await barisPonsel.getByRole("link", { name: paketDefault.namaLayanan }).click();
  await halamanA.waitForURL(new RegExp(`/pesanan/${idPesanan}$`));
  await halamanA.setViewportSize({ width: 1280, height: 720 });
  await halamanA.goto(`${E2E.korporat()}/pesanan`);
  const daftarB = await bff(halamanB, "GET", "/v1/corporate/orders");
  expect(daftarB.status).toBe(200);
  expect(daftarB.teks).not.toContain(nomorPesanan);
  const detailB = await bff(halamanB, "GET", `/v1/corporate/orders/${idPesanan}`);
  expect(detailB.status).toBe(404);
  expect(detailB.teks).not.toContain(nomorPesanan);
});

test("PS-4c: tab Peserta pesanan menampilkan 4 peserta beku dengan kontak tersamar; perubahan data sesudah konfirmasi tidak mengubahnya (US-1906 AC2, KR-24, KR-26)", async () => {
  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}`);
  await expect(halamanA.getByRole("navigation", { name: "Bagian pesanan" })).toBeVisible();
  await expect(halamanA.locator("dt", { hasText: "Pilihan peserta" }).locator("xpath=following-sibling::dd[1]")).toContainText(grupInti.nama);
  await halamanA.getByRole("navigation", { name: "Bagian pesanan" }).getByRole("link", { name: "Peserta" }).click();
  await halamanA.waitForURL(/\/pesanan\/[0-9a-f-]{36}\/peserta$/);
  const tabel = halamanA.getByRole("table", { name: "Peserta pesanan" });
  await expect(tabel.locator("tbody tr")).toHaveCount(PESERTA);
  expect(await tabel.innerText()).not.toMatch(/e2e-[0-9a-f]{32}@/);
  sql(E2E.dbSuperuser(), `UPDATE app.corporate_participant SET full_name = 'Nama Diubah E2E', version = version + 1, updated_at = now() WHERE id = :'id'::uuid`, {
    id: grupInti.peserta[1] ?? "",
  });
  await halamanA.reload();
  await expect(tabel.locator("tbody tr")).toHaveCount(PESERTA);
  await expect(tabel).toContainText(`Peserta ${grupInti.nama} 2`);
  await expect(tabel).not.toContainText("Nama Diubah E2E");
});

test("PS-4b: tepat satu job email InvoiceIssued per HR aktif perusahaan, tidak ada untuk perusahaan lain; satu invoice asli per pesanan (US-1909 AC7, KEPUTUSAN-1291, TD-421)", () => {
  const idInvoice = sql(
    E2E.dbSuperuser(),
    `SELECT id::text FROM app.b2b_invoice WHERE invoice_number = :'nomor'`,
    { nomor: nomorInvoice },
  );
  expect(idInvoice).toMatch(/^[0-9a-f-]{36}$/);
  const jumlahInvoice = sql(
    E2E.dbSuperuser(),
    `SELECT count(*) FROM app.b2b_invoice WHERE corporate_order_id = :'pesanan'`,
    { pesanan: idPesanan },
  );
  expect(jumlahInvoice).toBe("1");
  // Antrean `notification_corporate_email` (app.job, Paket 4): kunci deduplikasi memuat kode kejadian, ID invoice, ID akun.
  const kunci = sql(
    E2E.dbSuperuser(),
    `SELECT dedupe_key FROM app.job WHERE job_type = 'notification_corporate_email' AND dedupe_key LIKE :'pola' ORDER BY dedupe_key`,
    { pola: `notification_corporate_email:corporate_invoice_issued:${idInvoice}:%` },
  )
    .split("\n")
    .filter((k) => k !== "");
  const akunHr = (email: string): string =>
    sql(E2E.dbSuperuser(), `SELECT id::text FROM app.account WHERE email = :'email' AND status = 'active'`, { email });
  const idA1 = akunHr(hrA.email);
  const idA2 = akunHr(hrA2.email);
  const idB = akunHr(hrB.email);
  expect(new Set([idA1, idA2, idB]).size).toBe(3);
  const diharapkan = [idA1, idA2].map((a) => `notification_corporate_email:corporate_invoice_issued:${idInvoice}:${a}`).sort();
  expect(kunci).toEqual(diharapkan);
  // HR perusahaan B tidak mendapat email invoice apa pun.
  const untukB = sql(
    E2E.dbSuperuser(),
    `SELECT count(*) FROM app.job WHERE job_type = 'notification_corporate_email' AND dedupe_key LIKE :'pola'`,
    { pola: `notification_corporate_email:%:%:${idB}` },
  );
  expect(untukB).toBe("0");
});

test("PS-5: HR perusahaan lain tidak dapat membuka pesanan itu: halaman 'Data tidak ditemukan' dan API 404, tanpa bocor, daftarnya kosong (US-1904 AC3, KU-03)", async () => {
  await halamanB.goto(`${E2E.korporat()}/pesanan/${idPesanan}`);
  await expect(halamanB.getByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeVisible();
  await expect(halamanB.locator("body")).not.toContainText(paketDefault.namaLayanan);
  const r = await bff(halamanB, "GET", `/v1/corporate/orders/${idPesanan}`);
  expect(r.status).toBe(404);
  expect(r.teks).not.toContain(paketDefault.namaLayanan);
  expect(r.teks).not.toContain(perusahaanA.namaBadan);
  const jawabanAcak = await bff(halamanB, "GET", "/v1/corporate/orders/00000000-0000-7000-8000-000000000000");
  expect(rc(r.teks)).toBeDefined();
  expect(rc(r.teks)).toBe(rc(jawabanAcak.teks));
  // Tab peserta pesanan A dari perusahaan B: halaman dan API sama dengan pesanan yang tidak ada.
  await halamanB.goto(`${E2E.korporat()}/pesanan/${idPesanan}/peserta`);
  await expect(halamanB.getByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeVisible();
  const peserta = await bff(halamanB, "GET", `/v1/corporate/orders/${idPesanan}/participants`);
  expect(peserta.status).toBe(404);
  expect(peserta.teks).not.toContain(grupInti.nama);
  await halamanB.goto(`${E2E.korporat()}/pesanan`);
  await expect(halamanB.getByRole("heading", { level: 2, name: "Belum ada pesanan" })).toBeVisible();
});

/** Cuplikan halaman penuh di dua lebar untuk tinjauan visual US-1920 (pola korporat-profil.spec.ts); hanya bila
 * E2E_CUPLIKAN_BATAL=<direktori lokal> (US-1908: E2E_CUPLIKAN_UNDANGAN) diisi. Data seluruhnya sintetis. */
async function foto(p: Page, nama: string, variabel = "E2E_CUPLIKAN_BATAL"): Promise<void> {
  const dir = process.env[variabel];
  if (dir === undefined || dir === "") return;
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' });
  await p.evaluate(() => document.fonts.ready);
  for (const l of [
    { label: "desktop", width: 1440, height: 900 },
    { label: "ponsel", width: 390, height: 844 },
  ]) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await p.evaluate(() => {
      window.scrollTo(0, 0);
    });
    await jeda(500);
    await p.screenshot({ path: `${dir}/${nama}-${l.label}.png`, fullPage: true });
  }
  await p.setViewportSize({ width: 1280, height: 720 });
}

test("PS-6: HR perusahaan lain tidak dapat membatalkan pesanan itu (404 sama dengan pesanan yang tidak ada); HR pemilik membatalkan lewat dialog, pesanan dan invoice Dibatalkan, ulangan tidak mengubah apa pun (US-1920 AC1, AC5, AC7, AC9)", async () => {
  const jalurBatal = `/v1/corporate/orders/${idPesanan}/cancel`;
  const lain = await bff(halamanB, "POST", jalurBatal);
  expect(lain.status).toBe(404);
  expect(lain.teks).not.toContain(paketDefault.namaLayanan);
  const acak = await bff(halamanB, "POST", "/v1/corporate/orders/00000000-0000-7000-8000-000000000000/cancel");
  expect(rc(lain.teks)).toBe(rc(acak.teks));
  const statusDb = () =>
    sql(
      E2E.dbSuperuser(),
      `SELECT o.status || ':' || i.status FROM app.corporate_order_state o JOIN app.b2b_invoice inv ON inv.corporate_order_id = o.corporate_order_id
         JOIN app.b2b_invoice_state i ON i.b2b_invoice_id = inv.id WHERE o.corporate_order_id = :'pesanan'`,
      { pesanan: idPesanan },
    );
  expect(statusDb()).toBe("awaiting_payment:issued");

  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}`);
  await expect(halamanA.getByRole("heading", { level: 2, name: "Ubah pesanan" })).toBeVisible();
  await foto(halamanA, "01-menunggu-pembayaran");
  await halamanA.getByRole("button", { name: "Batalkan pesanan" }).click();
  const dialog = halamanA.getByRole("alertdialog", { name: "Batalkan pesanan ini?" });
  await expect(dialog).toContainText(`Invoice ${nomorInvoice} ikut dibatalkan dan pesanan tidak dapat dikembalikan.`);
  await foto(halamanA, "02-dialog-konfirmasi");
  await dialog.getByRole("button", { name: "Kembali" }).click();
  await expect(dialog).toHaveCount(0);
  expect(statusDb()).toBe("awaiting_payment:issued");

  await halamanA.getByRole("button", { name: "Batalkan pesanan" }).click();
  await dialog.getByRole("button", { name: "Batalkan pesanan" }).click();
  await expect(halamanA.getByText("Pesanan dibatalkan", { exact: true })).toBeVisible();
  await expect(halamanA.locator(".kp-baris-status")).toContainText("Dibatalkan");
  await expect(halamanA.getByRole("list", { name: "Riwayat status pesanan" })).toContainText("Dibatalkan");
  await expect(halamanA.getByRole("button", { name: "Batalkan pesanan" })).toHaveCount(0);
  await expect(halamanA.getByRole("link", { name: "Buat pesanan pengganti" })).toBeVisible();
  expect(statusDb()).toBe("cancelled:cancelled");
  await foto(halamanA, "03-pesanan-dibatalkan");

  // Ulangan (klik ganda, tab lain): 200 dengan pesanan yang sama, tanpa transisi atau audit tambahan.
  const transisi = () =>
    sql(
      E2E.dbSuperuser(),
      `SELECT (SELECT count(*) FROM app.corporate_order_status_event WHERE corporate_order_id = :'pesanan')
          || ':' || (SELECT count(*) FROM app.b2b_invoice_status_event h JOIN app.b2b_invoice inv ON inv.id = h.b2b_invoice_id WHERE inv.corporate_order_id = :'pesanan')`,
      { pesanan: idPesanan },
    );
  const sebelum = transisi();
  const ulang = await bff(halamanA, "POST", jalurBatal);
  expect(ulang.status).toBe(200);
  expect(ulang.teks).toContain('"status":"cancelled"');
  expect(transisi()).toBe(sebelum);

  // Invoice ikut Dibatalkan, tidak perlu dibayar, rekening tujuan tidak tampil.
  await halamanA.getByRole("link", { name: "Lihat invoice" }).click();
  await expect(halamanA.getByText("Invoice ini sudah dibatalkan", { exact: true })).toBeVisible();
  await expect(halamanA.getByRole("heading", { name: "Rekening tujuan" })).toHaveCount(0);
  await foto(halamanA, "04-invoice-dibatalkan");
  await halamanA.goto(`${E2E.korporat()}/pesanan`);
  await expect(halamanA.getByRole("row").filter({ hasText: paketDefault.namaLayanan })).toContainText("Dibatalkan");
});

test("PS-7: 'Buat pesanan pengganti' membuka wizard berisi paket, lokasi on-site, alamat, dan grup pesanan yang dibatalkan (US-1920 AC2)", async () => {
  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}`);
  await halamanA.getByRole("link", { name: "Buat pesanan pengganti" }).click();
  await halamanA.waitForURL(/\/pesanan\/baru\?pengganti=[0-9a-f-]{36}$/);
  await expect(halamanA.getByRole("heading", { level: 1, name: "Buat pesanan pengganti" })).toBeVisible();
  await expect(halamanA.getByText("Isian dari pesanan yang dibatalkan", { exact: true })).toBeVisible();
  await expect(halamanA.getByRole("button", { name: `Layanan terpilih ${paketDefault.namaLayanan} di ${paketDefault.namaRekanan}` })).toBeVisible();
  await foto(halamanA, "05-wizard-pengganti");
  await halamanA.getByRole("button", { name: "Lanjut ke lokasi" }).click();
  await expect(halamanA.getByLabel(/Di kantor perusahaan/)).toBeChecked();
  await expect(halamanA.getByLabel("Alamat pelaksanaan")).toHaveValue("Jl. Kantor Sintetis No. 7, Jakarta");
  await halamanA.getByRole("button", { name: "Lanjut ke peserta" }).click();
  await expect(halamanA.getByRole("checkbox", { name: new RegExp(`^${grupInti.nama}`) })).toBeChecked();
  await expect(halamanA.getByRole("checkbox", { name: new RegExp(`^${grupLain.nama}`) })).toBeChecked();
  await expect(jumlahTerpilih(halamanA)).toHaveText(String(PESERTA));
});

test("PS-8: status undangan per peserta di tab Peserta; belum lunas tanpa aksi, sesudah lunas HR mengirim undangan (antre + job + E-18 bertenant); HR lain 404 sama dengan yang tidak ada; tanpa data akun pasien (US-1908 AC1, AC1b, AC8, AC9)", async () => {
  test.setTimeout(180_000);
  const grup = buatGrupPeserta(perusahaanA.nib, hrA.email, "Undangan E2E", 3);
  const pratinjau = await bff(halamanA, "POST", "/v1/corporate/order-participant-previews", {
    catalog_item_id: paketAturan.idPaket,
    participant_group_ids: [grup.id],
    limit: 50,
  });
  expect(pratinjau.status).toBe(200);
  const isian = {
    catalog_item_id: paketAturan.idPaket,
    location_kind: "partner_site",
    participant_group_ids: [grup.id],
    participant_set_version: (JSON.parse(pratinjau.teks) as { data: { participant_set_version: string } }).data.participant_set_version,
  };
  const ringkasan = await bff(halamanA, "POST", "/v1/corporate/order-quotes", isian);
  expect(ringkasan.status).toBe(200);
  const q = (JSON.parse(ringkasan.teks) as { data: { quote_id: string; quote_version: number } }).data;
  const dibuat = await bff(halamanA, "POST", "/v1/corporate/orders", { ...isian, quote_id: q.quote_id, quote_version: q.quote_version });
  expect(dibuat.status).toBe(201);
  const pesanan = (JSON.parse(dibuat.teks) as { data: { corporate_order_id: string } }).data.corporate_order_id;
  const target = grup.peserta[0] ?? "";
  const jalur = `/v1/corporate/orders/${pesanan}/participants/${target}/invitation-resends`;

  // Menunggu pembayaran (PT-63, bawaan "sesudah lunas"): semua "Belum dikirim", tanpa tombol; kirim ulang ditolak 3139.
  await halamanA.goto(`${E2E.korporat()}/pesanan/${pesanan}/peserta`);
  const tabel = halamanA.getByRole("table", { name: "Peserta pesanan" });
  await expect(tabel.locator("tbody tr")).toHaveCount(3);
  await expect(tabel.getByText("Belum dikirim", { exact: true })).toHaveCount(3);
  await expect(tabel.getByText("Dikirim otomatis setelah pesanan lunas")).toHaveCount(3);
  await expect(tabel.getByRole("button")).toHaveCount(0);
  await foto(halamanA, "01-belum-lunas", "E2E_CUPLIKAN_UNDANGAN");
  const awal = await bff(halamanA, "POST", jalur);
  expect(awal.status).toBe(409);
  expect(rc(awal.teks)).toBe(RC.undanganTidakDapatDikirimUlang);

  // Lunas: pencatatan pembayaran B2B diuji di backoffice-mutasi; di sini lewat fixture transisi sistem (pola lib/mutasi.ts).
  sql(
    E2E.dbSuperuser(),
    `BEGIN;
     INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES (uuidv7(), :'pesanan'::uuid, 2, 'awaiting_payment', 'paid_awaiting_schedule', 'system', uuidv7());
     UPDATE app.corporate_order_state SET status = 'paid_awaiting_schedule', version = 2, updated_at = now() WHERE corporate_order_id = :'pesanan'::uuid;
     COMMIT;`,
    { pesanan },
  );

  // HR perusahaan lain: 404 dengan kode sama seperti pesanan yang tidak ada (KU-03), tanpa undangan tercipta.
  const lain = await bff(halamanB, "POST", jalur);
  const acak = await bff(halamanB, "POST", `/v1/corporate/orders/00000000-0000-7000-8000-000000000000/participants/${target}/invitation-resends`);
  expect(lain.status).toBe(404);
  expect(rc(lain.teks)).toBe(rc(acak.teks));
  const jumlahUndangan = () =>
    sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.corporate_invitation WHERE corporate_order_id = :'pesanan'::uuid", { pesanan });
  expect(jumlahUndangan()).toBe("0");

  // Pekerja undangan E2E tidak diberi pengaturan undangan, jadi status tetap deterministik ("Sedang disiapkan").
  await halamanA.reload();
  await expect(tabel.getByRole("button", { name: /^Kirim undangan untuk / })).toHaveCount(3);
  await expect(tabel.getByText("Sedang disiapkan")).toHaveCount(3);
  const baris = tabel.getByRole("row").filter({ hasText: "Undangan E2E 1" });
  await baris.getByRole("button", { name: "Kirim undangan untuk Peserta Undangan E2E 1" }).click();
  await expect(halamanA.getByText("Undangan sedang dikirim", { exact: true })).toBeVisible();
  // Kiriman pertama: tidak ada tautan sebelumnya yang perlu disebut tidak berlaku.
  await expect(halamanA.getByText(/sebelumnya tidak berlaku/)).toHaveCount(0);
  await expect(baris).toContainText("Menunggu dikirim");
  await expect(baris.getByRole("button")).toHaveCount(0);
  await foto(halamanA, "02-sesudah-kirim", "E2E_CUPLIKAN_UNDANGAN");
  await halamanA.reload();
  await expect(baris).toContainText("Menunggu dikirim");
  expect(jumlahUndangan()).toBe("1");
  // Token baru dibuat pekerja saat mengirim (hanya hash yang disimpan); satu job kirim per undangan.
  expect(
    sql(
      E2E.dbSuperuser(),
      `SELECT (SELECT count(*) FROM app.corporate_invitation_token t JOIN app.corporate_invitation i ON i.id = t.corporate_invitation_id
                WHERE i.corporate_order_id = :'pesanan'::uuid)
          || ':' || (SELECT count(*) FROM app.job j JOIN app.corporate_invitation i ON j.payload->>'invitation_id' = i.id::text
                WHERE j.job_type = 'corporate_invitation_send' AND i.corporate_order_id = :'pesanan'::uuid)`,
      { pesanan },
    ),
  ).toBe("0:1");
  expect(await halamanA.locator("main").innerText()).not.toMatch(/e2e-[0-9a-f]{32}@/);

  let sisa = "";
  for (let i = 0; i < 30; i += 1) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa === "0") break;
    await jeda(1_000);
  }
  expect(sisa).toBe("0");
  const idA = sql(E2E.dbSuperuser(), "SELECT id::text FROM app.corporate_client WHERE nib = :'nib' AND deleted_at IS NULL", {
    nib: perusahaanA.nib,
  });
  expect(
    sql(
      E2E.dbAudit(),
      `SELECT count(*) FROM audit.audit_event
        WHERE event_code = 'e_18' AND action_name = 'corporate_invitation_resent' AND outcome = 'success' AND tenant_id = :'tenant'`,
      { tenant: idA },
    ),
  ).toBe("1");
});
