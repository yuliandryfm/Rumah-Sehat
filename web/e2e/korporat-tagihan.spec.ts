// CR-047 Paket 5b: uji ujung ke ujung invoice B2B (US-1909) di peramban sungguhan: layar KR-24 sesudah konfirmasi,
// daftar dan detail invoice HR dengan semua isian AC1, unduh PDF (AC3, E-12), status "Lewat jatuh tempo" (AC5), isolasi
// HR perusahaan lain dengan ID maupun nomor (AC4), serta Keuangan membatalkan + menerbitkan pengganti yang lalu dilihat
// HR (AC2, TD-441). KEPUTUSAN-1370 s.d. KEPUTUSAN-1379.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh korporat-tagihan.spec.ts` (stack sekali pakai yang sama dengan
// korporat-pesan.spec.ts; KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Skenario berurutan dan berbagi
// keadaan (dua perusahaan Aktif, satu paket, satu pesanan lewat UI, satu invoice lewat jatuh tempo dari fixture SQL
// lib/tagihan.ts), mode serial.
//
// Angka acuan (tarif uji 10%, margin aturan 10%, AB-11a): harga rekanan Rp10.010 + margin 1.001 = Rp11.011 per peserta;
// 4 peserta: subtotal Rp44.044, PPN per pihak (rekanan 40.040 x 10% = 4.004, Ruang Sehat 4.004 x 10% = 400,4 menjadi
// 400) = Rp4.404, total Rp48.448. CR-057 Paket 4A (US-1909 AC1, AC7): invoice baru atas nama klinik (salinan penerbit
// dari fixture rekanan lib/katalog.ts) dengan baris harga klinik dan "Biaya platform Ruang Sehat" serta PPN per pihak,
// tanpa rekening tujuan. Rekening `CORPORATE_BILLING_*` di scripts/e2e-korporat.sh (sintetis) tetap diisi justru untuk
// membuktikan rekening konfigurasi tidak pernah masuk invoice, layar, maupun PDF.

import { expect, test, type Browser, type BrowserContext, type Locator, type Page } from "@playwright/test";
import { LABEL_DOKUMEN, aktivasiDariEmail, dataPerusahaan, daftarPerusahaan, masuk, masukPertama, unggahDokumen, type DataPerusahaan } from "./lib/alur.ts";
import { bff, rc } from "./lib/bff.ts";
import { buatAdmin, passwordAcak, sql } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn, type PaketUji } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru, type Akun } from "./lib/mfa.ts";
import { buatGrupPeserta, jumlahTerpilih, pilihGrup, type GrupUji } from "./lib/peserta-pesanan.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { invoiceLewatJatuhTempo, type InvoiceLama } from "./lib/tagihan.ts";

test.describe.configure({ mode: "serial" });

const PESERTA = 4;
const TEKS_SYARAT = "Saya menyetujui syarat dan ketentuan pemesanan layanan korporat Ruang Sehat.";
const TOMBOL_KONFIRMASI = "Konfirmasi pesanan dan terbitkan invoice";
const REKENING = { bank: "Bank Uji Sintetis", pemilik: "PT Uji Sintetis Ruang Sehat", nomor: "0000000000" };
const NOMOR_INVOICE = /^IV-\d{6}-[0-9A-HJKMNP-TV-Z]{6}$/;
/** Nomor rekening uji berdiri sendiri (bukan bagian NPWP klinik uji yang 16 digit nol, lib/katalog.ts). */
const NOMOR_REKENING_LEPAS = /(?<![0-9])0{10}(?![0-9])/;

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let perusahaanA: DataPerusahaan;
let perusahaanB: DataPerusahaan;
let hrA: Akun;
let paket: PaketUji;
let halamanA: Page;
let halamanB: Page;
let halamanKeuangan: Page;
let idInvoice = "";
let nomorInvoice = "";
let nomorPengganti = "";
let lama: InvoiceLama;
/** Grup peserta sintetis perusahaan A untuk wizard pesanan (CR-051 P4). */
let grupA: GrupUji;

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta", acceptDownloads: true });
  konteks.push(k);
  return k.newPage();
}

/** Perusahaan Aktif dengan satu HR yang sudah masuk (persiapan, bukan skenario; alurnya diuji di korporat-cr021). */
async function perusahaanAktif(browser: Browser, verifikator: Page, huruf: string): Promise<{ data: DataPerusahaan; hr: Akun; halaman: Page }> {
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

/** Nilai `dd` sesudah `dt` berlabel `label` di halaman. */
/** Lebar ponsel 390 px: halaman tidak melebar (tabel rincian bergulir di wadahnya sendiri). */
async function pasDiPonsel(p: Page): Promise<void> {
  const awal = p.viewportSize();
  await p.setViewportSize({ width: 390, height: 844 });
  expect(await p.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  if (awal !== null) await p.setViewportSize(awal);
}

function nilai(p: Page | Locator, label: string) {
  return p.locator("dt", { hasText: new RegExp(`^${label}$`) }).locator("xpath=following-sibling::dd[1]");
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(900_000);
  pasangTarifPpn(1_000);
  paket = buatPaket({ awalan: "Tagihan", hargaRekanan: 10_010, marginBp: 1_000, min: 1, maks: 50, onsite: false });
  const verifikator = await buatAdmin("verifikator-tagihan", ["verifier"]);
  const vp = await konteksBaru(browser);
  await masuk(vp, E2E.backoffice(), verifikator.akun);
  const a = await perusahaanAktif(browser, vp, "T");
  perusahaanA = a.data;
  hrA = a.hr;
  halamanA = a.halaman;
  const b = await perusahaanAktif(browser, vp, "U");
  perusahaanB = b.data;
  halamanB = b.halaman;
  const keuangan = await buatAdmin("keuangan-tagihan", ["finance"]);
  halamanKeuangan = await konteksBaru(browser);
  await masuk(halamanKeuangan, E2E.backoffice(), keuangan.akun);
  expect(perusahaanA.npwp).not.toBe(perusahaanB.npwp);
  grupA = buatGrupPeserta(perusahaanA.nib, hrA.email, "Tagihan E2E", PESERTA);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("TG-1: konfirmasi pesanan membuka layar KR-24 dengan status, nomor invoice, langkah berikutnya, dan tombol Lihat invoice / Lihat peserta pesanan / Pesan lagi (US-1906 AC2, TD-382, CR-051 P4)", async () => {
  await halamanA.goto(`${E2E.korporat()}/katalog`);
  await halamanA.getByRole("link", { name: `Pilih layanan ${paket.namaLayanan} di ${paket.namaRekanan}` }).click();
  await halamanA.waitForURL(/\/pesanan\/baru\?paket=/);
  await halamanA.getByRole("button", { name: "Lanjut ke peserta" }).click();
  await pilihGrup(halamanA, [grupA.nama]);
  await expect(jumlahTerpilih(halamanA)).toHaveText(String(PESERTA));
  await halamanA.getByRole("button", { name: "Lanjut ke ringkasan" }).click();
  await expect(halamanA.getByRole("heading", { level: 2, name: "Ringkasan dan konfirmasi" })).toBeVisible();
  await halamanA.getByLabel(TEKS_SYARAT).check();
  await halamanA.getByRole("button", { name: TOMBOL_KONFIRMASI }).click();
  await halamanA.waitForURL(/\/pesanan\/[0-9a-f-]{36}\/dibuat$/);
  await expect(halamanA.getByRole("heading", { level: 1, name: "Pesanan dibuat dan invoice terbit" })).toBeVisible();
  await expect(nilai(halamanA, "Status pesanan")).toContainText("Menunggu pembayaran");
  nomorInvoice = (await nilai(halamanA, "Nomor invoice").innerText()).trim();
  expect(nomorInvoice).toMatch(NOMOR_INVOICE);
  await expect(nilai(halamanA, "Total tagihan")).toHaveText("Rp48.448");
  await expect(halamanA.getByRole("heading", { level: 2, name: "Langkah berikutnya" })).toBeVisible();
  await expect(halamanA.getByRole("link", { name: "Lihat peserta pesanan" })).toHaveAttribute("href", /\/pesanan\/[0-9a-f-]{36}\/peserta$/);
  await expect(halamanA.getByRole("button", { name: "Unggah peserta" })).toHaveCount(0);
  await expect(halamanA.getByRole("link", { name: "Pesan lagi" })).toHaveAttribute("href", "/katalog");
  await halamanA.getByRole("link", { name: "Lihat invoice" }).click();
  await halamanA.waitForURL(/\/tagihan\/[0-9a-f-]{36}$/);
  idInvoice = new URL(halamanA.url()).pathname.split("/").pop() ?? "";
  expect(idInvoice).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}$/);
});

test("TG-2: detail invoice memuat semua isian AC1 (penerbit klinik, data perusahaan, harga klinik, biaya platform, PPN per pihak, total, bukan Faktur Pajak) tanpa peserta dan tanpa rekening tujuan (US-1909 AC1, AC6, AC7)", async () => {
  await expect(halamanA.getByRole("heading", { level: 1, name: `Invoice ${nomorInvoice}` })).toBeVisible();
  await expect(halamanA.locator(".kp-baris-status")).toContainText("Terbit");
  const ditagihkan = halamanA.getByRole("region", { name: "Ditagihkan kepada" });
  await expect(nilai(ditagihkan, "Nama perusahaan")).toHaveText(perusahaanA.namaBadan);
  await expect(nilai(ditagihkan, "NPWP")).toHaveText(perusahaanA.npwp);
  await expect(nilai(ditagihkan, "Alamat kantor")).toHaveText(perusahaanA.alamat);
  await expect(nilai(halamanA, "Jatuh tempo")).toContainText("(14 hari kalender)");
  // Penerbit = klinik pelaksana (salinan saat terbit), Ruang Sehat sebagai platform dan penagih.
  const penerbit = halamanA.getByRole("region", { name: "Diterbitkan oleh" });
  await expect(nilai(penerbit, "Klinik")).toHaveText(paket.namaRekanan);
  await expect(nilai(penerbit, "Alamat")).toHaveText("Jl. Uji Sintetis No. 2, Jakarta Selatan, DKI Jakarta");
  await expect(nilai(penerbit, "NPWP")).toHaveText("0000000000000000");
  await expect(penerbit).toContainText("Ruang Sehat bertindak sebagai platform dan penagih lewat payment gateway.");
  const klinik = halamanA.getByRole("row").filter({ hasText: `Harga layanan klinik: ${paket.namaLayanan}` });
  await expect(klinik).toContainText("4 orang × Rp10.010");
  await expect(klinik).toContainText("Rp40.040");
  const platform = halamanA.getByRole("row").filter({ hasText: "Biaya platform Ruang Sehat" });
  await expect(platform).toContainText("4 orang × Rp1.001");
  await expect(platform).toContainText("Rp4.004");
  await expect(halamanA.getByRole("row", { name: /^Subtotal/ })).toContainText("Rp44.044");
  await expect(halamanA.getByRole("row", { name: /^PPN klinik \(10%\)/ })).toContainText("Rp4.004");
  await expect(halamanA.getByRole("row", { name: /^PPN Ruang Sehat \(10%\)/ })).toContainText("Rp400");
  await expect(halamanA.getByRole("row", { name: /^Total/ })).toContainText("Rp48.448");
  await expect(halamanA.getByText("Dokumen ini bukan Faktur Pajak.")).toBeVisible();
  const teks = await halamanA.locator("body").innerText();
  expect(teks).not.toMatch(/margin|pkp|rekening/i);
  expect(teks).not.toContain(hrA.email);
  for (const r of [REKENING.bank, REKENING.pemilik]) expect(teks).not.toContain(r);
  expect(teks).not.toMatch(NOMOR_REKENING_LEPAS);
  await pasDiPonsel(halamanA);
  await cuplik(halamanA, "tagihan-detail-atas-nama-klinik");
  // Detail dengan nomor invoice di URL menampilkan invoice yang sama.
  await halamanA.goto(`${E2E.korporat()}/tagihan/${nomorInvoice}`);
  await expect(halamanA.getByRole("heading", { level: 1, name: `Invoice ${nomorInvoice}` })).toBeVisible();
});

test("TG-3: unduh menghasilkan PDF invoice-<nomor>.pdf berisi nomor, NPWP perusahaannya, dan total (US-1909 AC3, KEPUTUSAN-1370)", async () => {
  const unduhan = halamanA.waitForEvent("download");
  await halamanA.getByRole("button", { name: "Unduh invoice (PDF)" }).click();
  const d = await unduhan;
  expect(d.suggestedFilename()).toBe(`invoice-${nomorInvoice}.pdf`);
  // Peramban jarak jauh (connectOptions): berkas dibaca lewat stream, bukan jalur lokal.
  const potongan: Buffer[] = [];
  for await (const c of await d.createReadStream()) potongan.push(Buffer.from(c as Uint8Array));
  const isi = Buffer.concat(potongan);
  expect(isi.subarray(0, 8).toString("latin1")).toBe("%PDF-1.4");
  const teks = isi.toString("latin1");
  expect(teks).toContain(nomorInvoice);
  expect(teks).toContain(perusahaanA.npwp);
  expect(teks).toContain("Rp48.448");
  expect(teks).not.toContain(perusahaanB.npwp);
  // CR-057 Paket 4A: PDF atas nama klinik, bukan Faktur Pajak, tanpa rekening tujuan (US-1909 AC1, AC7).
  expect(teks).toContain(paket.namaRekanan);
  expect(teks).toContain("Biaya platform Ruang Sehat");
  expect(teks).toContain("Dokumen ini bukan Faktur Pajak.");
  for (const r of [REKENING.bank, REKENING.pemilik, "Rekening"]) expect(teks).not.toContain(r);
  // Hanya string teks halaman (operand `(...)`), bukan tabel xref PDF yang memuat offset 10 digit nol.
  const teksHalaman = [...teks.matchAll(/\(((?:\\.|[^\\)])*)\)/g)].map((m) => m[1]).join("\n");
  expect(teksHalaman).toContain("Dokumen ini bukan Faktur Pajak.");
  expect(teksHalaman).not.toMatch(NOMOR_REKENING_LEPAS);
});

test("TG-4: invoice Terbit yang melewati jatuh tempo tampil 'Lewat jatuh tempo' di daftar dan detail tanpa tombol Bayar, dengan arahan ke Layanan Pelanggan dan tanpa sanksi yang dikarang (US-1909 AC5, AC9, PT-63)", async () => {
  lama = invoiceLewatJatuhTempo(perusahaanA.nib, hrA.email, paket.namaLayanan, 2, 30);
  await halamanA.goto(`${E2E.korporat()}/tagihan`);
  await expect(halamanA.getByRole("heading", { level: 1, name: "Tagihan" })).toBeVisible();
  const barisLama = halamanA.getByRole("row").filter({ hasText: lama.nomor });
  const barisBaru = halamanA.getByRole("row").filter({ hasText: nomorInvoice });
  await expect(barisLama).toContainText("Lewat jatuh tempo");
  await expect(barisBaru).toContainText("Terbit");
  await expect(barisBaru).not.toContainText("Lewat jatuh tempo");
  await barisLama.getByRole("link", { name: lama.nomor }).click();
  await expect(halamanA.getByRole("heading", { level: 1, name: `Invoice ${lama.nomor}` })).toBeVisible();
  await expect(halamanA.locator(".kp-baris-status")).toContainText("Lewat jatuh tempo");
  await expect(halamanA.getByText("Invoice sudah lewat jatuh tempo")).toBeVisible();
  await expect(halamanA.getByText(/Hubungi Layanan Pelanggan Ruang Sehat untuk meminta invoice pengganti/)).toBeVisible();
  await expect(halamanA.getByRole("region", { name: "Pembayaran" })).toHaveCount(0);
  await expect(halamanA.getByRole("button", { name: /^Bayar/ })).toHaveCount(0);
  const teksLama = await halamanA.locator("body").innerText();
  expect(teksLama).not.toMatch(/denda|sanksi|rekening/i);
  // Invoice lama (sebelum Paket 4A) memuat rekening di basis data, tetapi HR tidak pernah melihatnya (AC7).
  for (const r of [REKENING.bank, REKENING.pemilik]) expect(teksLama).not.toContain(r);
  expect(teksLama).not.toMatch(NOMOR_REKENING_LEPAS);
  await pasDiPonsel(halamanA);
  await cuplik(halamanA, "tagihan-detail-lewat-jatuh-tempo");
  // Status tersimpan tetap Terbit; "Lewat jatuh tempo" diturunkan saat dibaca (KEPUTUSAN-1371).
  expect(sql(E2E.dbSuperuser(), "SELECT status FROM app.b2b_invoice_state WHERE b2b_invoice_id = :'id'", { id: lama.id })).toBe("issued");
});

test("TG-5: HR perusahaan lain mendapat 'Data tidak ditemukan' dan 404 dengan ID maupun nomor invoice, tanpa berkas dan tanpa bocor (US-1909 AC4, KU-03)", async () => {
  for (const r of [idInvoice, nomorInvoice]) {
    await halamanB.goto(`${E2E.korporat()}/tagihan/${r}`);
    await expect(halamanB.getByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeVisible();
    await expect(halamanB.locator("body")).not.toContainText(perusahaanA.namaBadan);
    await expect(halamanB.getByRole("button", { name: /Unduh/ })).toHaveCount(0);
  }
  const acak = await bff(halamanB, "GET", "/v1/corporate/invoices/00000000-0000-7000-8000-000000000000");
  expect(acak.status).toBe(404);
  for (const jalur of [
    `/v1/corporate/invoices/${idInvoice}`,
    `/v1/corporate/invoices/${nomorInvoice}`,
    `/v1/corporate/invoices/${idInvoice}/document`,
    `/v1/corporate/invoices/${nomorInvoice}/document`,
  ]) {
    const r = await bff(halamanB, "GET", jalur);
    expect(r.status, jalur).toBe(404);
    expect(rc(r.teks), jalur).toBe(rc(acak.teks));
    for (const rahasia of [perusahaanA.namaBadan, perusahaanA.npwp, nomorInvoice, REKENING.nomor]) {
      expect(r.teks.includes(rahasia), jalur).toBe(false);
    }
  }
  await halamanB.goto(`${E2E.korporat()}/tagihan`);
  await expect(halamanB.getByRole("heading", { level: 2, name: "Belum ada invoice" })).toBeVisible();
});

test("TG-6: Keuangan membatalkan invoice dan menerbitkan pengganti dengan alasan; HR melihat invoice lama Dibatalkan yang menaut ke pengganti (US-1909 AC2, TD-441)", async () => {
  await halamanKeuangan.goto(`${E2E.backoffice()}/invoice-korporat`);
  await expect(halamanKeuangan.getByRole("heading", { level: 1, name: "Invoice korporat" })).toBeVisible();
  const baris = halamanKeuangan.getByRole("row").filter({ hasText: nomorInvoice });
  await expect(baris).toContainText(perusahaanA.namaBadan);
  await expect(baris).toContainText("Terbit");
  // NPWP dan rekening tidak tampil di daftar Keuangan.
  expect(await halamanKeuangan.locator("body").innerText()).not.toContain(perusahaanA.npwp);
  await baris.getByRole("button", { name: `Batalkan dan ganti invoice ${nomorInvoice}` }).click();
  await halamanKeuangan.getByLabel("Alasan pembatalan").selectOption({ label: "Koreksi data perusahaan" });
  await halamanKeuangan.getByRole("button", { name: "Batalkan dan terbitkan pengganti" }).click();
  const info = halamanKeuangan.getByText(/Invoice pengganti IV-\d{6}-[0-9A-HJKMNP-TV-Z]{6} terbit/);
  await expect(info).toBeVisible();
  nomorPengganti = /Invoice pengganti (IV-\d{6}-[0-9A-HJKMNP-TV-Z]{6})/.exec(await info.innerText())?.[1] ?? "";
  expect(nomorPengganti).toMatch(NOMOR_INVOICE);
  expect(nomorPengganti).not.toBe(nomorInvoice);
  await expect(halamanKeuangan.getByRole("row").filter({ hasText: nomorInvoice }).first()).toBeVisible();
  // TD-870: detail Keuangan menampilkan klinik penerbit, tanpa rekening tujuan dan berita transfer kosong.
  await halamanKeuangan.getByRole("row").filter({ hasText: nomorPengganti }).getByRole("link", { name: nomorPengganti }).click();
  await expect(halamanKeuangan.getByRole("heading", { level: 1, name: nomorPengganti })).toBeVisible();
  const pesanan = halamanKeuangan.locator(".bo-dl");
  await expect(pesanan).toContainText(`Penerbit${paket.namaRekanan}`);
  await expect(pesanan).not.toContainText("Rekening tujuan");
  await expect(pesanan).not.toContainText("Berita transfer");
  await cuplik(halamanKeuangan, "backoffice-invoice-penerbit-klinik");

  await halamanA.goto(`${E2E.korporat()}/tagihan`);
  const barisPengganti = halamanA.getByRole("row").filter({ hasText: nomorPengganti });
  await expect(barisPengganti).toContainText(`Pengganti ${nomorInvoice}`);
  await expect(barisPengganti).toContainText("Terbit");
  await expect(barisPengganti).toContainText("Rp48.448");
  const barisAsli = halamanA.getByRole("row").filter({ hasText: nomorInvoice }).filter({ hasNotText: nomorPengganti });
  await expect(barisAsli).toContainText("Dibatalkan");
  await halamanA.goto(`${E2E.korporat()}/tagihan/${idInvoice}`);
  await expect(halamanA.getByText("Invoice ini sudah dibatalkan")).toBeVisible();
  await halamanA.getByRole("link", { name: nomorPengganti }).click();
  await expect(halamanA.getByRole("heading", { level: 1, name: `Invoice ${nomorPengganti}` })).toBeVisible();
  await expect(nilai(halamanA, "Menggantikan invoice")).toHaveText(nomorInvoice);
  // Invoice lama tidak pernah diubah (ADR-004): baris aslinya tetap, hanya riwayat status yang bertambah.
  expect(
    sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.b2b_invoice WHERE id = :'id' AND invoice_number = :'nomor'", { id: idInvoice, nomor: nomorInvoice }),
  ).toBe("1");
  expect(sql(E2E.dbSuperuser(), "SELECT status FROM app.b2b_invoice_state WHERE b2b_invoice_id = :'id'", { id: idInvoice })).toBe("cancelled");
});

test("TG-7: unduhan tercatat E-12 bertenant perusahaan A atas objek invoice, tanpa NPWP dan nomor rekening lengkap di audit (US-1909 AC3, ADR-005)", async () => {
  let sisa = "";
  for (let i = 0; i < 30; i += 1) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa === "0") break;
    await new Promise((r) => setTimeout(r, 1_000));
  }
  expect(sisa).toBe("0");
  const idA = sql(E2E.dbSuperuser(), "SELECT id::text FROM app.corporate_client WHERE nib = :'nib' AND deleted_at IS NULL", { nib: perusahaanA.nib });
  const unduh = sql(
    E2E.dbAudit(),
    `SELECT count(*) FROM audit.audit_event
      WHERE event_code = 'e_12' AND action_name = 'b2b_invoice_downloaded' AND outcome = 'success'
        AND object_id = :'objek' AND tenant_id = :'tenant'`,
    { objek: idInvoice, tenant: idA },
  );
  expect(Number(unduh)).toBe(1);
  // Kolom hash rantai dikecualikan: hash genesis bernilai nol semua dan bertabrakan dengan nomor rekening dummy (semua nol).
  const isiAudit = sql(E2E.dbAudit(), "SELECT coalesce(string_agg((to_jsonb(e) - 'prev_hash' - 'event_hash')::text, E'\\n'), '') FROM audit.audit_event e");
  for (const [i, s] of [perusahaanA.npwp, perusahaanB.npwp, REKENING.nomor, nomorInvoice].entries()) {
    expect(isiAudit.includes(s), `nilai ke-${String(i)} muncul di audit`).toBe(false);
  }
});
