// TD-1501 (tabel Back Office di ponsel 390 px) dan TD-850 (nomor pesanan di layar pesanan korporat Back Office).
//
// TP-1..TP-6: enam tabel (audit log, pemantauan integrasi rekanan, kelola admin, invoice korporat, mutasi bank,
// keuangan rekanan) memakai pola tabel ringkas `@rs/ui/tabel-ringkas.css` (KEPUTUSAN-2220): di ponsel tidak ada gulir
// samping (halaman maupun bungkus tabel), kolom kunci (Status, Aksi) tetap terlihat di dalam layar, kolom sekunder
// tersembunyi dan isinya tampil berlabel di bawah sel utama; di desktop 1440 semua kolom tampil dan ringkasan tersembunyi.
// TP-7: pesanan korporat menampilkan nomor pesanan dan dapat dicari menurut nomor penuh atau sebagian, huruf kecil
// diterima, nomor yang tidak ada = keadaan kosong, teks yang pasti bukan nomor tidak dikirim.
// TP-8 (TD-1540): pesanan korporat memakai pola yang sama. TP-9..TP-11 (TD-1542): antrean keluhan, antrean hak subjek
// data, dan layanan rekanan (varian aksi-bawah) memakai pola yang sama; data dari API pasien dan fixture katalog.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-tabel-ponsel.spec.ts` (stack sekali pakai). Data sintetis
// (fixture lib/mutasi.ts, lib/tagihan.ts, lib/katalog.ts). Cuplikan tinjauan visual hanya bila E2E_CUPLIKAN_BO15=<direktori
// lokal> diisi: setiap tabel difoto "sebelum" (kelas pola dilepas lewat DOM, jadi tata letak lama yang bergulir samping)
// dan "sesudah" pada 1440 dan 390 px.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { jeda, masuk, pngSintetis } from "./lib/alur.ts";
import { buatAdmin, sql, uuidv7 } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { apiPasien, pasienAktif } from "./lib/pasien.ts";
import { perusahaanAktifSql, type PerusahaanUji } from "./lib/mutasi.ts";
import { invoiceLewatJatuhTempo, type InvoiceLama } from "./lib/tagihan.ts";

test.describe.configure({ mode: "serial" });

const DIR = process.env["E2E_CUPLIKAN_BO15"] ?? "";
const konteks: BrowserContext[] = [];
let keuangan: Page;
let keuangan2: Page;
let auditor: Page;
let superAdmin: Page;
let verifikator: Page;
let layanan: Page;
let pdp: Page;
let namaRekananPaket = "";
let a: PerusahaanUji;
let b: PerusahaanUji;
let invA: InvoiceLama;
let invB: InvoiceLama;

async function halamanBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: true, locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  konteks.push(k);
  return k.newPage();
}

async function sebagai(browser: Browser, awalan: string, peran: Parameters<typeof buatAdmin>[1]): Promise<Page> {
  const admin = await buatAdmin(awalan, peran);
  const p = await halamanBaru(browser);
  await masuk(p, E2E.backoffice(), admin.akun);
  return p;
}

/** Rekanan Aktif sintetis (superuser, pola backoffice-integrasi-rekanan.spec.ts). */
function buatRekanan(jenis: "clinic" | "lab", nama: string, integrasi: "active" | "testing"): void {
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name,
                              time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at)
       VALUES (:'id', :'legal', :'nama', :'jenis', 'Jl. Uji Sintetis No. 5', 'Sulawesi Selatan', 'Makassar',
               'Asia/Makassar', 'own_system', 'active', :'integrasi', now() - interval '2 days');`,
    { id: uuidv7(), legal: `PT ${nama}`, nama, jenis, integrasi },
  );
}

/** Lebar kerja: foto penuh halaman (font cuplikan Liberation Sans, pola backoffice-cuplikan.spec.ts). */
async function foto(p: Page, nama: string): Promise<void> {
  if (DIR === "") return;
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' });
  await p.evaluate(() => document.fonts.ready);
  await jeda(400);
  // Potong 1300 px pertama: halaman penuh audit log dan kelola admin terlalu tinggi untuk ditinjau.
  await p.screenshot({ path: `${DIR}/${nama}.png`, fullPage: true, clip: { x: 0, y: 0, width: p.viewportSize()?.width ?? 1440, height: 1300 } });
}

const KELAS_POLA = ["rs-tabel-ringkas", "rs-tabel-ringkas--aksi-bawah"] as const;

interface Rencana {
  readonly nama: string;
  readonly rute: string;
  /** Nama tabel (caption). */
  readonly tabel: string;
  /** Judul kolom sekunder yang harus tersembunyi di ponsel. */
  readonly sembunyi: readonly string[];
  /** Judul kolom kunci yang tetap terlihat di ponsel. */
  readonly kunci: readonly string[];
  /** Baris pertama memuat lencana status yang harus terlihat di dalam layar. */
  readonly lencana: boolean;
  /** Langkah sesudah halaman dibuka (mis. memilih rekanan) sebelum tabel tampil. */
  readonly siapkan?: (p: Page) => Promise<void>;
}

/** Sapuan satu tabel: tanpa gulir samping di 390, kolom kunci terlihat, ringkasan tampil; di 1440 semua kolom tampil. */
async function periksa(p: Page, r: Rencana): Promise<void> {
  await p.setViewportSize({ width: 1440, height: 900 });
  await p.goto(`${E2E.backoffice()}${r.rute}`);
  await r.siapkan?.(p);
  const tabel = p.getByRole("table", { name: r.tabel });
  await expect(tabel).toBeVisible();
  await expect(tabel.locator("tbody tr").first()).toBeVisible();
  // Desktop: semua kolom terlihat, ringkasan ponsel tersembunyi.
  for (const h of [...r.sembunyi, ...r.kunci]) await expect(tabel.getByRole("columnheader", { name: h, exact: true })).toBeVisible();
  await expect(tabel.locator(".rs-ringkas-ponsel").first()).toBeHidden();
  await foto(p, `${r.nama}-sesudah-desktop`);

  // Sebelum (emulasi): kelas pola dilepas, tata letak lama.
  await p.setViewportSize({ width: 390, height: 844 });
  if (DIR !== "") {
    await p.addStyleTag({ content: ".rs-ringkas-ponsel{display:none !important}" }); // ringkasan belum ada di tata letak lama
    await tabel.evaluate((t, kelas) => {
      t.classList.remove(...kelas);
    }, [...KELAS_POLA]);
    await foto(p, `${r.nama}-sebelum-ponsel`);
    const gulirLama = await p.locator(".bo-tabel-bungkus").first().evaluate((el) => el.scrollWidth - el.clientWidth);
    test.info().annotations.push({ type: "sebelum", description: `${r.nama}: gulir samping bungkus tabel ${String(gulirLama)} px di 390 px` });
  }
  await p.reload(); // kembali ke tata letak sesudah (kelas pola dari server)
  await r.siapkan?.(p);
  await expect(tabel).toBeVisible();
  await expect(tabel.locator("tbody tr").first()).toBeVisible();

  // Sesudah: halaman dan bungkus tabel tidak bergulir ke samping.
  expect(await p.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  const gulir = await p.locator(".bo-tabel-bungkus").first().evaluate((el) => el.scrollWidth - el.clientWidth);
  expect(gulir, `${r.nama}: bungkus tabel bergulir ${String(gulir)} px`).toBeLessThanOrEqual(0);
  // Kolom sekunder tersembunyi, ringkasan tampil, kolom kunci tetap terlihat.
  for (const h of r.sembunyi) await expect(tabel.getByRole("columnheader", { name: h, exact: true })).toBeHidden();
  await expect(tabel.locator(".rs-ringkas-ponsel").first()).toBeVisible();
  const baris = tabel.locator("tbody tr").first();
  const sel = baris.locator(":scope > th:visible, :scope > td:visible");
  expect(await sel.count()).toBeGreaterThan(0);
  for (const kotak of await sel.evaluateAll((els) => els.map((e) => e.getBoundingClientRect().toJSON() as { x: number; width: number }))) {
    expect(kotak.x).toBeGreaterThanOrEqual(0);
    expect(kotak.x + kotak.width).toBeLessThanOrEqual(390.5);
  }
  if (r.lencana) {
    const lencana = baris.locator(".rs-badge:visible").first();
    await expect(lencana).toBeVisible();
    const k = await lencana.boundingBox();
    expect((k?.x ?? 0) + (k?.width ?? 999)).toBeLessThanOrEqual(390.5);
  }
  // Ringkasan memuat label dan nilai (dt/dd), bukan sel kosong.
  expect((await baris.locator(".rs-ringkas-ponsel dt").count()) > 0).toBe(true);
  const tinggi = (await baris.boundingBox())?.height ?? 0;
  test.info().annotations.push({ type: "baris", description: `${r.nama}: tinggi baris pertama ${String(Math.round(tinggi))} px di 390 px` });
  await foto(p, `${r.nama}-sesudah-ponsel`);
  await p.setViewportSize({ width: 1440, height: 900 });
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(900_000);
  pasangTarifPpn(1_100);
  const paket = buatPaket({ awalan: "TabelPonsel", hargaRekanan: 300_000, marginBp: 1_000, min: 1, maks: 500, onsite: true });
  namaRekananPaket = paket.namaRekanan;
  a = perusahaanAktifSql("Sinar");
  b = perusahaanAktifSql("Arunika");
  invA = invoiceLewatJatuhTempo(a.nib, a.emailHr, paket.namaLayanan, 40, 30);
  invB = invoiceLewatJatuhTempo(b.nib, b.emailHr, paket.namaLayanan, 25, 0);
  buatRekanan("clinic", `Klinik Tabel ${String(Date.now()).slice(-5)}`, "active");
  buatRekanan("lab", `Lab Tabel ${String(Date.now()).slice(-5)}`, "testing");
  keuangan = await sebagai(browser, "keuangan-tabel-1", ["finance"]);
  keuangan2 = await sebagai(browser, "keuangan-tabel-2", ["finance"]);
  auditor = await sebagai(browser, "auditor-tabel", ["auditor"]);
  superAdmin = await sebagai(browser, "super-tabel", ["super_admin"]);
  verifikator = await sebagai(browser, "verifikator-tabel", ["verifier"]);
  layanan = await sebagai(browser, "layanan-tabel", ["customer_service"]);
  pdp = await sebagai(browser, "pdp-tabel", ["privacy_officer"]);
  // Satu tiket keluhan dan satu permintaan hak subjek dari pasien sintetis (API pasien, pola backoffice-keluhan dan
  // backoffice-hak-subjek).
  const pasien = await pasienAktif(await halamanBaru(browser), "pasien-tabel", "Rina Pasien Sintetis");
  const tiket = await apiPasien("POST", "/patient/v1/complaints", pasien.token.access, { category: "payment", body: "Tagihan terpotong dua kali (uji tabel ponsel)." });
  expect(tiket.status, tiket.teks).toBe(201);
  const penerima = sql(
    E2E.dbSuperuser(),
    `SELECT cr.id::text FROM app.care_recipient cr JOIN app.patient p ON p.id = cr.patient_id
      WHERE p.account_id = :'akun' AND cr.is_account_owner AND cr.deleted_at IS NULL`,
    { akun: pasien.accountId },
  );
  const hsd = await apiPasien("POST", "/patient/v1/data-subject-requests", pasien.token.access, { request_type: "rectification", care_recipient_id: penerima });
  expect(hsd.status, hsd.teks).toBe(201);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("TP-0: Keuangan mencatat satu mutasi dan Keuangan kedua menyetujuinya (data tabel mutasi bank)", async () => {
  test.setTimeout(300_000);
  await keuangan.goto(`${E2E.backoffice()}/mutasi-bank/catat`);
  await keuangan.getByLabel("Referensi bank").fill(`MLN-TABEL-${String(Date.now()).slice(-6)}`);
  await keuangan.getByLabel("Nominal (Rp)").fill(String(invA.total));
  await keuangan.getByLabel("Nama pengirim").fill(a.nama.toUpperCase());
  await keuangan.getByLabel("4 digit terakhir rekening pengirim").fill(String(918).padStart(4, "0"));
  await keuangan.getByLabel("Berita transfer (opsional)").fill(invA.nomor);
  await keuangan.getByLabel("Berkas bukti transfer").setInputFiles({ name: "bukti-transfer.png", mimeType: "image/png", buffer: pngSintetis(91) });
  await keuangan.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }).click();
  await keuangan.waitForURL(/\/mutasi-bank\/[0-9a-f-]{36}\?baru=1$/);
  await keuangan2.goto(`${E2E.backoffice()}/persetujuan-keuangan`);
  await keuangan2.getByRole("list", { name: "Menunggu persetujuan" }).getByRole("button").first().click();
  await keuangan2.getByLabel(/Saya sudah mencocokkan rekening tujuan/).check();
  await keuangan2.getByRole("button", { name: "Setujui" }).click();
  await expect(keuangan2.getByText(/Mutasi .* disetujui\./)).toBeVisible();
});

test("TP-1: audit log: Event, Hasil, dan Lihat tetap terlihat di 390 px; waktu, aktor, objek, dan IP berlabel di bawah event", async () => {
  await periksa(auditor, {
    nama: "audit-log",
    rute: "/audit-log",
    tabel: "Audit log, terbaru lebih dulu",
    sembunyi: ["Waktu (WIB)", "Aktor", "Objek", "Alamat IP"],
    kunci: ["Event", "Hasil", "Aksi"],
    lencana: true,
  });
});

test("TP-2: pemantauan integrasi rekanan: Rekanan, Status integrasi, dan Lihat tetap terlihat", async () => {
  await periksa(verifikator, {
    nama: "integrasi-rekanan",
    rute: "/integrasi-rekanan",
    tabel: "Pemantauan integrasi rekanan",
    sembunyi: ["Sinkron terakhir berhasil", "Galat 24 jam"],
    kunci: ["Rekanan", "Status integrasi"],
    lencana: true,
  });
});

test("TP-3: kelola admin: Nama dan Status di baris pertama, email, sub-peran, dan aplikasi berlabel, tombol aksi satu baris di bawahnya", async () => {
  await periksa(superAdmin, {
    nama: "kelola-admin",
    rute: "/kelola-admin",
    tabel: "Akun admin Ruang Sehat",
    sembunyi: ["Email", "Sub-peran", "Aplikasi"],
    kunci: ["Nama", "Status", "Aksi"],
    lencana: true,
  });
});

test("TP-4: invoice korporat: Nomor invoice dan Status di baris pertama, rincian berlabel, aksi di bawah", async () => {
  await periksa(keuangan, {
    nama: "invoice-korporat",
    rute: "/invoice-korporat",
    tabel: "Invoice B2B semua perusahaan",
    sembunyi: ["Perusahaan", "Paket", "Terbit", "Jatuh tempo", "Total", "Dibayar"],
    kunci: ["Nomor invoice", "Status"],
    lencana: true,
  });
});

test("TP-5: mutasi bank: Referensi bank dan Status di baris pertama, nominal, pengirim, dan alokasi berlabel", async () => {
  await periksa(keuangan, {
    nama: "mutasi-bank",
    rute: "/mutasi-bank",
    tabel: "Mutasi bank",
    sembunyi: ["Tanggal valuta", "Pengirim", "Nominal", "Alokasi"],
    kunci: ["Referensi bank", "Status"],
    lencana: true,
  });
});

test("TP-6: keuangan rekanan: Rekanan, Perjanjian korporat, dan Lihat tetap terlihat; rekening dan pajak berlabel", async () => {
  await periksa(keuangan, {
    nama: "rekanan-keuangan",
    rute: "/rekanan-keuangan",
    tabel: "Keuangan rekanan",
    sembunyi: ["Rekening settlement", "Pajak"],
    kunci: ["Rekanan", "Perjanjian korporat"],
    lencana: true,
  });
});

test("TP-7 (TD-850): pesanan korporat menampilkan nomor pesanan dan dapat dicari menurut nomor penuh atau sebagian", async () => {
  await layanan.goto(`${E2E.backoffice()}/pesanan-korporat`);
  const tabel = layanan.getByRole("table", { name: "Pesanan korporat semua perusahaan" });
  await expect(tabel.getByText(invA.nomorPesanan, { exact: true })).toBeVisible();
  await expect(tabel.getByText(invB.nomorPesanan, { exact: true })).toBeVisible();
  await foto(layanan, "pesanan-korporat-nomor-desktop");

  const kotak = layanan.getByRole("searchbox", { name: "Nomor pesanan" });
  // Akhiran 6 karakter berhuruf kecil: server menaikkan huruf; hanya pesanan A yang tersisa.
  const akhiranA = invA.nomorPesanan.slice(-6);
  const jawab = layanan.waitForResponse(
    (r) => new URL(r.url()).pathname === "/bff/backoffice/v1/corporate-orders" && new URL(r.url()).searchParams.get("q") === akhiranA.toLowerCase(),
  );
  await kotak.fill(akhiranA.toLowerCase());
  expect((await jawab).status()).toBe(200);
  await expect(tabel.getByText(invA.nomorPesanan, { exact: true })).toBeVisible();
  await expect(tabel.getByText(invB.nomorPesanan, { exact: true })).toHaveCount(0);
  await expect(tabel.getByText(a.nama)).toBeVisible();

  // Nomor penuh pesanan B (Enter mengirim seketika).
  await kotak.fill(invB.nomorPesanan);
  await kotak.press("Enter");
  await expect(tabel.getByText(invB.nomorPesanan, { exact: true })).toBeVisible();
  await expect(tabel.getByText(invA.nomorPesanan, { exact: true })).toHaveCount(0);

  // Nomor yang tidak ada: keadaan kosong, bukan galat.
  await kotak.fill("PK-000000-000000");
  await kotak.press("Enter");
  await expect(layanan.getByRole("heading", { name: "Tidak ada pesanan dengan nomor itu" })).toBeVisible();
  await foto(layanan, "pesanan-korporat-kosong-desktop");

  // Teks yang pasti bukan nomor tidak dikirim ke server; petunjuk tampil.
  const kirim: string[] = [];
  layanan.on("request", (r) => {
    if (new URL(r.url()).pathname === "/bff/backoffice/v1/corporate-orders") kirim.push(new URL(r.url()).searchParams.get("q") ?? "");
  });
  await kotak.fill("PK%");
  await kotak.press("Enter");
  await jeda(900);
  await expect(layanan.getByText("Nomor pesanan hanya berisi huruf, angka, dan tanda hubung.")).toBeVisible();
  expect(kirim).not.toContain("PK%");

  // Mengosongkan kotak mengembalikan semua pesanan.
  await kotak.fill("");
  await expect(tabel.getByText(invA.nomorPesanan, { exact: true })).toBeVisible();
  await expect(tabel.getByText(invB.nomorPesanan, { exact: true })).toBeVisible();

  // Ponsel: kotak cari penuh lebar dan halaman tidak melebar.
  await layanan.setViewportSize({ width: 390, height: 844 });
  await kotak.fill(invA.nomorPesanan);
  await kotak.press("Enter");
  await expect(tabel.getByText(invA.nomorPesanan, { exact: true })).toBeVisible();
  expect(await layanan.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  await foto(layanan, "pesanan-korporat-nomor-ponsel");
  await layanan.setViewportSize({ width: 1440, height: 900 });
});

test("TP-8 (TD-1540): pesanan korporat: Perusahaan dan paket serta Status tetap; klinik, penerusan, peserta, dan jadwal berlabel", async () => {
  await periksa(layanan, {
    nama: "pesanan-korporat",
    rute: "/pesanan-korporat",
    tabel: "Pesanan korporat semua perusahaan",
    sembunyi: ["Klinik pelaksana", "Penerusan ke klinik", "Peserta", "Jadwal"],
    kunci: ["Perusahaan dan paket", "Status"],
    lencana: true,
  });
});

test("TP-9 (TD-1542): antrean keluhan: Nomor tiket, Status, dan Buka tetap; kategori dan waktu berlabel", async () => {
  await periksa(layanan, {
    nama: "keluhan",
    rute: "/keluhan",
    tabel: "Antrean keluhan pasien",
    sembunyi: ["Kategori", "Di status ini sejak (WIB)", "Dibuat (WIB)"],
    kunci: ["Nomor tiket", "Status", "Aksi"],
    lencana: true,
  });
});

test("TP-10 (TD-1542): antrean hak subjek data: Nomor, Status, dan Buka tetap; sisa waktu, jenis, batas, dan diajukan berlabel", async () => {
  await periksa(pdp, {
    nama: "hak-subjek",
    rute: "/hak-subjek",
    tabel: "Antrean permintaan hak subjek data",
    sembunyi: ["Jenis", "Sisa waktu", "Batas waktu (WIB)", "Diajukan (WIB)"],
    kunci: ["Nomor", "Status", "Aksi"],
    lencana: true,
  });
});

test("TP-11 (TD-1542): layanan rekanan: nama layanan, harga dan rincian berlabel, Ubah harga dan Cabut satu baris penuh", async () => {
  await periksa(superAdmin, {
    nama: "rekanan-layanan",
    rute: "/rekanan-layanan",
    tabel: `Layanan ${namaRekananPaket}`,
    sembunyi: ["Jenis paket korporat", "On-site", "Harga rekanan per peserta", "Peserta"],
    kunci: ["Layanan", "Aksi"],
    lencana: false,
    siapkan: async (p) => {
      await p.getByLabel("Rekanan", { exact: true }).selectOption({ label: `${namaRekananPaket} (Jakarta Selatan)` });
    },
  });
});
