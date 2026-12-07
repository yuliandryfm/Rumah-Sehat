// CR-047: uji ujung ke ujung "Pesan layanan" korporat di peramban sungguhan, dari sisi HR (US-1905 bagian katalog,
// US-1906 AC1-AC4; KEPUTUSAN-1310/1311 margin default; KEPUTUSAN-1360 s.d. KEPUTUSAN-1369).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh korporat-pesan.spec.ts` (stack sekali pakai yang sama dengan
// korporat-cr021.spec.ts; KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Skenario berurutan dan berbagi
// keadaan (dua perusahaan Aktif, dua paket katalog, satu pesanan), mode serial.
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
  masuk,
  masukPertama,
  unggahDokumen,
  type DataPerusahaan,
} from "./lib/alur.ts";
import { bff, rc } from "./lib/bff.ts";
import { buatAdmin, emailAcak, passwordAcak, sql } from "./lib/fixture.ts";
import { bulatSetengahKeAtas, buatPaket, pasangTarifPpn, rupiah, type PaketUji } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru, type Akun } from "./lib/mfa.ts";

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
let nomorInvoice = "";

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
  await expect(halamanA.getByRole("link", { name: `Pilih paket ${paketDefault.namaLayanan} di ${paketDefault.namaRekanan}` })).toBeVisible();
  // Perusahaan lain melihat katalog yang sama (katalog bukan data tenant).
  await halamanB.goto(`${E2E.korporat()}/katalog`);
  await expect(barisKatalog(halamanB, paketDefault)).toContainText(rupiah(hargaDefault));
});

test("PS-2: 'Pilih paket' membuka /pesanan/baru; jumlah peserta di atas maksimal ditolak dengan pesan 'melebihi maksimal', tanpa ringkasan dan tanpa pesanan (US-1906 AC1, TD-342)", async () => {
  await halamanA.goto(`${E2E.korporat()}/katalog`);
  await halamanA.getByRole("link", { name: `Pilih paket ${paketDefault.namaLayanan} di ${paketDefault.namaRekanan}` }).click();
  await halamanA.waitForURL(/\/pesanan\/baru\?paket=/);
  await expect(halamanA.getByRole("heading", { level: 1, name: `Pesan ${paketDefault.namaLayanan}` })).toBeVisible();
  await halamanA.getByLabel("Jumlah peserta").fill(String(paketDefault.maks + 1));
  await halamanA.getByRole("button", { name: "Lihat ringkasan" }).click();
  await expect(halamanA.getByText("Jumlah peserta melebihi maksimal paket.")).toBeVisible();
  await expect(halamanA.getByRole("heading", { level: 1, name: "Ringkasan pesanan" })).toHaveCount(0);
  const daftar = await bff(halamanA, "GET", "/v1/corporate/orders");
  expect(daftar.status).toBe(200);
  expect(daftar.teks).not.toContain(paketDefault.namaLayanan);
});

test("PS-3: lokasi on-site + jumlah peserta menghasilkan ringkasan dengan rincian harga dan baris 'Pajak PPN (10%)'; konfirmasi tanpa centang syarat ditolak di layar dengan galat (US-1906 AC1, AC3, KEPUTUSAN-168, KEPUTUSAN-1440)", async () => {
  await halamanA.getByLabel("Jumlah peserta").fill(String(PESERTA));
  await halamanA.getByLabel(/Di kantor perusahaan/).check();
  await halamanA.getByLabel("Alamat pelaksanaan").fill("Jl. Kantor Sintetis No. 7, Jakarta");
  await halamanA.getByRole("button", { name: "Lihat ringkasan" }).click();
  await expect(halamanA.getByRole("heading", { level: 1, name: "Ringkasan pesanan" })).toBeVisible();
  const tabel = halamanA.getByRole("table", { name: "Rincian harga pesanan" });
  await expect(tabel.getByRole("row", { name: /^Harga per peserta/ })).toContainText("Rp10.511");
  await expect(tabel.getByRole("row", { name: /^Jumlah ditagih/ })).toContainText("4 orang");
  await expect(tabel.getByRole("row", { name: /^Subtotal/ })).toContainText("Rp42.044");
  await expect(tabel.getByRole("row", { name: /^Pajak PPN \(10%\)/ })).toContainText("Rp4.204");
  await expect(tabel.getByRole("row", { name: /^Total/ })).toContainText("Rp46.248");
  await expect(halamanA.getByRole("definition").filter({ hasText: "Jl. Kantor Sintetis No. 7, Jakarta" })).toBeVisible();
  // Margin dan harga rekanan bukan baris di ringkasan (AB-13).
  expect(await halamanA.locator("body").innerText()).not.toMatch(/margin/i);
  // Tombol utama tidak dinonaktifkan untuk validasi (KEPUTUSAN-168, KEPUTUSAN-1440): tanpa centang, menekan konfirmasi
  // menampilkan galat di kotak centang, memindah fokus ke sana, dan tidak membuat pesanan (URL tetap).
  const konfirmasi = halamanA.getByRole("button", { name: TOMBOL_KONFIRMASI });
  const syarat = halamanA.getByLabel(TEKS_SYARAT);
  await expect(konfirmasi).toBeEnabled();
  const urlRingkasan = halamanA.url();
  await konfirmasi.click();
  await expect(halamanA.getByText(PESAN_WAJIB_SETUJU)).toBeVisible();
  await expect(syarat).toBeFocused();
  await expect(syarat).toHaveAttribute("aria-invalid", "true");
  expect(halamanA.url()).toBe(urlRingkasan);
  await expect(halamanA.getByRole("heading", { level: 1, name: "Ringkasan pesanan" })).toBeVisible();
  await syarat.check();
  await expect(halamanA.getByText(PESAN_WAJIB_SETUJU)).toHaveCount(0);
  await expect(konfirmasi).toBeEnabled();
});

test("PS-4: konfirmasi menerbitkan pesanan berstatus Menunggu pembayaran dengan harga terkunci dan invoice IV-YYMMDD-XXXXXX berjatuh tempo 14 hari (WIB); daftar /pesanan memuatnya (US-1906 AC2, AC4, AB-81, KEPUTUSAN-1320/1322)", async () => {
  const sebelum = tanggalWib(new Date());
  await halamanA.getByRole("button", { name: TOMBOL_KONFIRMASI }).click();
  // Pesanan baru membuka layar KR-24 (CR-047 Paket 5b, TD-382; isinya diuji korporat-tagihan.spec.ts TG-1), lalu detail.
  await halamanA.waitForURL(/\/pesanan\/[0-9a-f-]{36}\/dibuat$/);
  await expect(halamanA.getByRole("heading", { level: 1, name: "Pesanan dibuat dan invoice terbit" })).toBeVisible();
  await halamanA.getByRole("link", { name: "Lihat detail pesanan" }).click();
  await halamanA.waitForURL(/\/pesanan\/[0-9a-f-]{36}$/);
  idPesanan = new URL(halamanA.url()).pathname.split("/").pop() ?? "";
  expect(idPesanan).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}$/);
  await expect(halamanA.getByRole("heading", { level: 1, name: paketDefault.namaLayanan })).toBeVisible();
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
  await halamanB.goto(`${E2E.korporat()}/pesanan`);
  await expect(halamanB.getByRole("heading", { level: 2, name: "Belum ada pesanan" })).toBeVisible();
});
