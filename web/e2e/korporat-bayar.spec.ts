// CR-057 Paket 3 (TD-737 butir "spesifikasi E2E 3C", TD-755(c)): uji ujung ke ujung HR membayar invoice korporat dari
// menu Tagihan dengan DOKU SIMULASI (KEPUTUSAN-1773, KEPUTUSAN-1777) di peramban sungguhan. Cakupan:
// - US-1921 AC1 (metode, biaya, dan total dihitung server; QRIS Rp0), AC2 (percobaan dan split tercatat sebelum halaman
//   bayar; sisa waktu di detail tagihan), AC3 (kunci idempotensi sama = percobaan sama; isian beda = 3006), AC4 (status
//   dan isolasi perusahaan), AC5 (isian uang dari klien ditolak 1001), AC6 (instruksi aktif 3152; ganti metode CR-061),
//   AC9 (tarif berubah = 3155, rincian terbaru, setuju ulang);
// - US-1922 AC1 (Lunas otomatis: invoice Lunas, pesanan "Lunas, menunggu jadwal", satu tangkapan, email ke HR aktif,
//   E-08/E-09 bertenant), AC2 (hasil yang sama tidak berulang), AC6 (gagal = bukti saja, HR dapat memilih metode lagi).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh korporat-bayar.spec.ts` (proses `api` berjalan dengan
// CORPORATE_PAYMENT_GATEWAY=simulation), bukan oleh vitest atau scripts/verify.sh. Mode serial: skenario berbagi satu
// invoice perusahaan A dari pesanan lewat UI, perusahaan B hanya untuk isolasi.
//
// Angka acuan sama dengan korporat-tagihan.spec.ts (tarif uji 10%, margin 10%, 4 peserta): total invoice Rp48.448. Tarif
// bayar sintetis lib/bayar.ts: QRIS 0,7% dipotong dari bagian klinik (HR Rp0), VA tetap Rp4.000 lalu diubah Keuangan
// menjadi Rp5.000 (AC9).

import { expect, test, type Browser, type BrowserContext, type Locator, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { LABEL_DOKUMEN, aktivasiDariEmail, dataPerusahaan, daftarPerusahaan, masuk, masukPertama, unggahDokumen, type DataPerusahaan } from "./lib/alur.ts";
import { tungguRelayAudit, sqlAudit } from "./lib/audit.ts";
import { klinikSiapBayar, pasangTarifBayar, percobaanInvoice, ubahTarifVa, type MetodeUji } from "./lib/bayar.ts";
import { bff, rc, tanpaKorelasi } from "./lib/bff.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin, passwordAcak, sql, uuidv7 } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn, type PaketUji } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru, type Akun } from "./lib/mfa.ts";
import { buatGrupPeserta, jumlahTerpilih, pilihGrup } from "./lib/peserta-pesanan.ts";

test.describe.configure({ mode: "serial" });

const PESERTA = 4;
const TEKS_SYARAT = "Saya menyetujui syarat dan ketentuan pemesanan layanan korporat Ruang Sehat.";
const TOMBOL_KONFIRMASI = "Konfirmasi pesanan dan terbitkan invoice";
const TOTAL_INVOICE = 48_448;
const BIAYA_VA = 4_000;
const BIAYA_VA_BARU = 5_000;
const RUTE_SIMULASI = /\/tagihan\/simulasi-pembayaran\/(KP-\d{6}-[0-9A-HJKMNP-TV-Z]{6})$/;

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let perusahaanA: DataPerusahaan;
let hrA: Akun;
let hrB: Akun;
let paket: PaketUji;
let metode: MetodeUji;
let halamanA: Page;
let halamanB: Page;
let idPesanan = "";
let idInvoice = "";
let nomorInvoice = "";
/** Referensi `KP-` percobaan aktif yang dibuat lewat BFF (BY-4) dan dibuka lagi HR B. */
let referensiAktif = "";
let idPercobaanAktif = "";

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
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

function nilai(p: Page | Locator, label: string): Locator {
  return p.locator("dt", { hasText: new RegExp(`^${label}$`) }).locator("xpath=following-sibling::dd[1]");
}

function rupiah(n: number): string {
  return `Rp${String(n).replace(/\B(?=(\d{3})+(?!\d))/g, ".")}`;
}

/** Lebar ponsel 390 px: halaman tidak melebar. */
async function pasDiPonsel(p: Page): Promise<void> {
  const awal = p.viewportSize();
  await p.setViewportSize({ width: 390, height: 844 });
  expect(await p.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  if (awal !== null) await p.setViewportSize(awal);
}

interface Pilihan {
  readonly payable: boolean;
  readonly methods: { payment_method_fee_id: string; method_code: string; fee_idr: number; amount_idr: number }[];
  readonly attempt: { b2b_payment_attempt_id: string; status: string } | null;
}

async function pilihanBayar(p: Page, rujukan: string): Promise<Pilihan> {
  const r = await bff(p, "GET", `/v1/corporate/invoices/${rujukan}/payment-options`);
  expect(r.status, r.teks).toBe(200);
  return (JSON.parse(r.teks) as { data: Pilihan }).data;
}

function metodeDari(p: Pilihan, kode: string): Pilihan["methods"][number] {
  const m = p.methods.find((x) => x.method_code === kode);
  if (m === undefined) throw new Error(`metode ${kode} tidak ditawarkan`);
  return m;
}

function bodyBayar(m: Pilihan["methods"][number], kunci: string): Record<string, unknown> {
  return { idempotency_key: kunci, method_code: m.method_code, payment_method_fee_id: m.payment_method_fee_id, fee_idr: m.fee_idr };
}

const panelBayar = (p: Page): Locator => p.getByRole("region", { name: "Pembayaran" });

test.beforeAll(async ({ browser }) => {
  test.setTimeout(900_000);
  pasangTarifPpn(1_000);
  paket = buatPaket({ awalan: "Bayar", hargaRekanan: 10_010, marginBp: 1_000, min: 1, maks: 50, onsite: false });
  const verifikator = await buatAdmin("verifikator-bayar", ["verifier"]);
  klinikSiapBayar(paket.idPaket, verifikator.accountId);
  metode = pasangTarifBayar(BIAYA_VA);
  const vp = await konteksBaru(browser);
  await masuk(vp, E2E.backoffice(), verifikator.akun);
  const a = await perusahaanAktif(browser, vp, "Y");
  perusahaanA = a.data;
  hrA = a.hr;
  halamanA = a.halaman;
  const b = await perusahaanAktif(browser, vp, "Z");
  hrB = b.hr;
  halamanB = b.halaman;
  const grup = buatGrupPeserta(perusahaanA.nib, hrA.email, "Bayar E2E", PESERTA);
  // Pesanan lewat wizard (alurnya diuji di korporat-pesan/korporat-tagihan): invoice Terbit Rp48.448.
  await halamanA.goto(`${E2E.korporat()}/katalog`);
  await halamanA.getByRole("link", { name: `Pilih layanan ${paket.namaLayanan} di ${paket.namaRekanan}` }).click();
  await halamanA.waitForURL(/\/pesanan\/baru\?paket=/);
  await halamanA.getByRole("button", { name: "Lanjut ke peserta" }).click();
  await pilihGrup(halamanA, [grup.nama]);
  await expect(jumlahTerpilih(halamanA)).toHaveText(String(PESERTA));
  await halamanA.getByRole("button", { name: "Lanjut ke ringkasan" }).click();
  await halamanA.getByLabel(TEKS_SYARAT).check();
  await halamanA.getByRole("button", { name: TOMBOL_KONFIRMASI }).click();
  await halamanA.waitForURL(/\/pesanan\/[0-9a-f-]{36}\/dibuat$/);
  idPesanan = new URL(halamanA.url()).pathname.split("/")[2] ?? "";
  nomorInvoice = (await nilai(halamanA, "Nomor invoice").innerText()).trim();
  await expect(nilai(halamanA, "Total tagihan")).toHaveText(rupiah(TOTAL_INVOICE));
  await halamanA.getByRole("link", { name: "Lihat invoice" }).click();
  await halamanA.waitForURL(/\/tagihan\/[0-9a-f-]{36}$/);
  idInvoice = new URL(halamanA.url()).pathname.split("/").pop() ?? "";
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("BY-1: detail tagihan menampilkan metode aktif dengan biaya dan total dari server; QRIS tanpa biaya, VA menambah biaya ke total, nominal invoice tetap (US-1921 AC1)", async () => {
  await expect(halamanA.getByRole("heading", { level: 1, name: `Invoice ${nomorInvoice}` })).toBeVisible();
  const panel = panelBayar(halamanA);
  await expect(panel.getByRole("radio", { name: /^QRIS/ })).toBeVisible();
  await expect(panel.getByText("Tanpa biaya layanan pembayaran")).toBeVisible();
  const va = panel.getByRole("radio", { name: new RegExp(`^${metode.namaVa}`) });
  await expect(va).toBeVisible();
  await expect(panel.getByText(`Biaya layanan pembayaran ${rupiah(BIAYA_VA)}`)).toBeVisible();
  // QRIS terpilih (metode pertama): total dibayar = total invoice.
  await panel.getByRole("radio", { name: /^QRIS/ }).check();
  const rincian = panel.locator('dl[aria-label="Rincian pembayaran"]');
  await expect(nilai(rincian, "Total invoice")).toHaveText(rupiah(TOTAL_INVOICE));
  await expect(nilai(rincian, "Biaya layanan pembayaran")).toHaveText("Rp0");
  await expect(panel.getByRole("button", { name: `Bayar ${rupiah(TOTAL_INVOICE)}` })).toBeVisible();
  await va.check();
  await expect(nilai(rincian, "Biaya layanan pembayaran")).toHaveText(rupiah(BIAYA_VA));
  await expect(nilai(rincian, "Total dibayar")).toHaveText(rupiah(TOTAL_INVOICE + BIAYA_VA));
  await expect(panel.getByRole("button", { name: `Bayar ${rupiah(TOTAL_INVOICE + BIAYA_VA)}` })).toBeVisible();
  // Angka yang sama dari server; rincian invoice tidak berubah oleh pilihan metode.
  const p = await pilihanBayar(halamanA, idInvoice);
  expect(p.payable).toBe(true);
  expect(metodeDari(p, "QRIS")).toMatchObject({ fee_idr: 0, amount_idr: TOTAL_INVOICE });
  expect(metodeDari(p, metode.kodeVa)).toMatchObject({ fee_idr: BIAYA_VA, amount_idr: TOTAL_INVOICE + BIAYA_VA });
  await expect(halamanA.getByRole("row", { name: /^Total/ })).toContainText(rupiah(TOTAL_INVOICE));
  const teks = await halamanA.locator("body").innerText();
  expect(teks).not.toMatch(/margin|rekening|SBA-UJI|PT Klinik Sintetis/i);
  await pasDiPonsel(halamanA);
  await cuplik(halamanA, "bayar-01-pilih-metode");
});

test("BY-2: isian uang dari klien ditolak 1001, biaya yang tidak sesuai tarif ditolak 3155, tarif yang berubah setelah layar dimuat menampilkan rincian terbaru; semuanya tanpa percobaan (US-1921 AC5, AC9)", async () => {
  const p = await pilihanBayar(halamanA, idInvoice);
  const va = metodeDari(p, metode.kodeVa);
  for (const sisipan of [{ amount_idr: 1 }, { clinic_share_idr: 1 }, { settlement_account: "SBA-LAIN" }]) {
    const r = await bff(halamanA, "POST", `/v1/corporate/invoices/${idInvoice}/payment-attempts`, { ...bodyBayar(va, uuidv7()), ...sisipan });
    expect(r.status, r.teks).toBe(422);
    expect(rc(r.teks)).toBe(RC.dataTidakValid);
  }
  const murah = await bff(halamanA, "POST", `/v1/corporate/invoices/${idInvoice}/payment-attempts`, { ...bodyBayar(va, uuidv7()), fee_idr: 0 });
  expect(murah.status, murah.teks).toBe(409);
  expect(rc(murah.teks)).toBe(RC.biayaMetodeBerubah);
  expect(percobaanInvoice(idInvoice)).toBe("");

  // Keuangan mengubah tarif VA setelah HR membuka detail tagihan; HR menekan Bayar dengan biaya lama.
  const panel = panelBayar(halamanA);
  await expect(panel.getByRole("button", { name: `Bayar ${rupiah(TOTAL_INVOICE + BIAYA_VA)}` })).toBeVisible();
  ubahTarifVa(metode, BIAYA_VA_BARU);
  await panel.getByRole("button", { name: `Bayar ${rupiah(TOTAL_INVOICE + BIAYA_VA)}` }).click();
  await expect(panel.getByText("Biaya metode pembayaran berubah. Periksa rincian terbaru lalu bayar lagi.")).toBeVisible();
  await expect(panel.getByRole("button", { name: `Bayar ${rupiah(TOTAL_INVOICE + BIAYA_VA_BARU)}` })).toBeVisible();
  await expect(halamanA).toHaveURL(new RegExp(`/tagihan/${idInvoice}$`));
  expect(percobaanInvoice(idInvoice)).toBe("");
});

test("BY-3: Bayar membuka halaman bayar SIMULASI hanya untuk metode terpilih sesudah percobaan dan split tercatat; hasil gagal tidak melunasi dan HR dapat memilih metode lagi (US-1921 AC2, US-1922 AC6)", async () => {
  const panel = panelBayar(halamanA);
  await panel.getByRole("button", { name: `Bayar ${rupiah(TOTAL_INVOICE + BIAYA_VA_BARU)}` }).click();
  await halamanA.waitForURL(RUTE_SIMULASI);
  const referensi = RUTE_SIMULASI.exec(new URL(halamanA.url()).pathname)?.[1] ?? "";
  await expect(halamanA.getByRole("heading", { level: 1, name: "Simulasi pembayaran" })).toBeVisible();
  await expect(halamanA.getByText("SIMULASI: bukan halaman pembayaran sungguhan")).toBeVisible();
  await expect(halamanA.getByRole("heading", { level: 2, name: `Bayar dengan Virtual Account ${metode.bankVa}` })).toBeVisible();
  await expect(halamanA.getByRole("heading", { level: 2, name: "Bayar dengan QRIS" })).toHaveCount(0);
  const rincian = halamanA.getByRole("region", { name: "Rincian pembayaran" });
  await expect(nilai(rincian, "Invoice")).toHaveText(nomorInvoice);
  await expect(nilai(rincian, "Referensi pembayaran")).toHaveText(referensi);
  await expect(nilai(rincian, "Total invoice")).toHaveText(rupiah(TOTAL_INVOICE));
  await expect(nilai(rincian, "Biaya layanan pembayaran")).toHaveText(rupiah(BIAYA_VA_BARU));
  await expect(nilai(rincian, "Total dibayar")).toHaveText(rupiah(TOTAL_INVOICE + BIAYA_VA_BARU));
  await expect(nilai(rincian, "Status pembayaran")).toHaveText("Menunggu pembayaran");
  // Percobaan simulasi, biaya terkunci, dan baris split ke rekening settlement klinik sudah ada (ADR-015 butir 5).
  const baris = sql(
    E2E.dbSuperuser(),
    `SELECT a.gateway_provider || '|' || a.fee_idr::text || '|' || a.amount_idr::text || '|' || s.status || '|' ||
            (SELECT count(*) FROM app.b2b_fund_split_instruction_line l WHERE l.b2b_payment_attempt_id = a.id)::text
       FROM app.b2b_payment_attempt a JOIN app.b2b_payment_attempt_state s ON s.b2b_payment_attempt_id = a.id
      WHERE a.gateway_order_ref = :'ref'`,
    { ref: referensi },
  );
  const [penyedia, biaya, jumlah, status, split] = baris.split("|");
  expect([penyedia, biaya, jumlah, status]).toEqual(["doku_simulation", String(BIAYA_VA_BARU), String(TOTAL_INVOICE + BIAYA_VA_BARU), "instruction_issued"]);
  expect(Number(split)).toBeGreaterThanOrEqual(1);
  await pasDiPonsel(halamanA);
  await cuplik(halamanA, "bayar-02-simulasi-va");

  await halamanA.getByRole("button", { name: "Simulasikan pembayaran gagal" }).click();
  await expect(nilai(rincian, "Status pembayaran")).not.toHaveText("Menunggu pembayaran");
  await expect(halamanA.getByText("Pembayaran ini tidak lagi menunggu. Pilih metode lagi di halaman invoice untuk membuat pembayaran baru.")).toBeVisible();
  await expect(halamanA.getByRole("button", { name: /^Simulasikan/ })).toHaveCount(0);
  expect(percobaanInvoice(idInvoice)).toBe("failed=1");
  await halamanA.getByRole("link", { name: `Kembali ke invoice ${nomorInvoice}` }).click();
  await expect(halamanA.locator(".kp-baris-status")).toContainText("Terbit");
  await expect(panelBayar(halamanA).getByRole("radio", { name: /^QRIS/ })).toBeVisible();
  await expect(panelBayar(halamanA).getByRole("button", { name: /^Bayar Rp/ })).toBeVisible();
  expect(sql(E2E.dbSuperuser(), "SELECT status FROM app.b2b_invoice_state WHERE b2b_invoice_id = :'id'", { id: idInvoice })).toBe("issued");
});

test("BY-4: kunci idempotensi yang sama menghasilkan percobaan yang sama, isian beda ditolak 3006, percobaan baru tanpa rujukan ditolak 3152; detail tagihan menampilkan instruksi aktif dan batas waktunya (US-1921 AC2, AC3, AC6)", async () => {
  const p = await pilihanBayar(halamanA, idInvoice);
  const qris = metodeDari(p, "QRIS");
  const va = metodeDari(p, metode.kodeVa);
  const kunci = uuidv7();
  const jalur = `/v1/corporate/invoices/${idInvoice}/payment-attempts`;
  // Kiriman ganda berurutan (mis. klik ulang setelah jawaban lambat); bersamaan sudah diuji di corporate_gateway_payments.rs.
  const satu = await bff(halamanA, "POST", jalur, bodyBayar(qris, kunci));
  const dua = await bff(halamanA, "POST", jalur, bodyBayar(qris, kunci));
  expect(satu.status, satu.teks).toBe(200);
  expect(dua.status, dua.teks).toBe(200);
  const a1 = (JSON.parse(satu.teks) as { data: { attempt: { b2b_payment_attempt_id: string }; redirect_url: string } }).data;
  const a2 = (JSON.parse(dua.teks) as { data: { attempt: { b2b_payment_attempt_id: string }; redirect_url: string } }).data;
  expect(a2.attempt.b2b_payment_attempt_id).toBe(a1.attempt.b2b_payment_attempt_id);
  expect(a2.redirect_url).toBe(a1.redirect_url);
  idPercobaanAktif = a1.attempt.b2b_payment_attempt_id;
  referensiAktif = RUTE_SIMULASI.exec(new URL(a1.redirect_url).pathname)?.[1] ?? "";
  expect(referensiAktif).not.toBe("");
  const beda = await bff(halamanA, "POST", jalur, bodyBayar(va, kunci));
  expect(beda.status, beda.teks).toBe(409);
  expect(rc(beda.teks)).toBe(RC.kunciIdempotensiDipakai);
  const lain = await bff(halamanA, "POST", jalur, bodyBayar(va, uuidv7()));
  expect(lain.status, lain.teks).toBe(409);
  expect(rc(lain.teks)).toBe(RC.instruksiBayarAktif);
  expect(percobaanInvoice(idInvoice)).toBe("failed=1,instruction_issued=1");

  await halamanA.reload();
  const panel = panelBayar(halamanA);
  const terakhir = panel.locator('dl[aria-label="Pembayaran terakhir"]');
  await expect(nilai(terakhir, "Status pembayaran")).toHaveText("Menunggu pembayaran");
  await expect(nilai(terakhir, "Metode")).toHaveText("QRIS");
  await expect(nilai(terakhir, "Nominal")).toHaveText(rupiah(TOTAL_INVOICE));
  await expect(nilai(terakhir, "Bayar sebelum")).toContainText("WIB");
  await expect(panel.getByRole("button", { name: "Lanjutkan pembayaran" })).toBeVisible();
  await expect(panel.getByRole("button", { name: "Ganti metode pembayaran" })).toBeVisible();
  await pasDiPonsel(halamanA);
  await cuplik(halamanA, "bayar-03-instruksi-aktif");
});

test("BY-5: HR perusahaan lain mendapat 404 yang sama dengan ID acak untuk pilihan, pembuatan, lanjutkan, dan halaman simulasi, tanpa efek (US-1921 AC4, US-1904 AC3)", async () => {
  const acak = uuidv7();
  const pasangan: { metode: "GET" | "POST"; asli: string; tiruan: string; body?: unknown }[] = [
    { metode: "GET", asli: `/v1/corporate/invoices/${idInvoice}/payment-options`, tiruan: `/v1/corporate/invoices/${acak}/payment-options` },
    { metode: "GET", asli: `/v1/corporate/invoices/${nomorInvoice}/payment-options`, tiruan: "/v1/corporate/invoices/IV-000000-000000/payment-options" },
    {
      metode: "POST",
      asli: `/v1/corporate/invoices/${idInvoice}/payment-attempts`,
      tiruan: `/v1/corporate/invoices/${acak}/payment-attempts`,
      body: { idempotency_key: uuidv7(), method_code: "QRIS", payment_method_fee_id: uuidv7(), fee_idr: 0 },
    },
    { metode: "POST", asli: `/v1/corporate/invoices/${idInvoice}/payment-instruction-resumes`, tiruan: `/v1/corporate/invoices/${acak}/payment-instruction-resumes` },
    { metode: "GET", asli: `/v1/corporate/payment-simulations/${referensiAktif}`, tiruan: "/v1/corporate/payment-simulations/KP-000000-000000" },
    {
      metode: "POST",
      asli: `/v1/corporate/payment-simulations/${referensiAktif}/outcomes`,
      tiruan: "/v1/corporate/payment-simulations/KP-000000-000000/outcomes",
      body: { outcome: "paid" },
    },
  ];
  for (const c of pasangan) {
    const asli = await bff(halamanB, c.metode, c.asli, c.body);
    const tiruan = await bff(halamanB, c.metode, c.tiruan, c.body);
    expect(asli.status, `${c.metode} ${c.asli}`).toBe(404);
    expect(rc(asli.teks)).toBe(RC.tidakDitemukan);
    expect(tanpaKorelasi(asli.teks), c.asli).toBe(tanpaKorelasi(tiruan.teks));
  }
  await halamanB.goto(`${E2E.korporat()}/tagihan/simulasi-pembayaran/${referensiAktif}`);
  await expect(halamanB.getByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeVisible();
  const teks = await halamanB.locator("body").innerText();
  expect(teks).not.toContain(nomorInvoice);
  expect(teks).not.toContain(perusahaanA.namaBadan);
  // Tidak ada efek: percobaan aktif A tetap satu dan tetap menunggu.
  expect(percobaanInvoice(idInvoice)).toBe("failed=1,instruction_issued=1");
});

test("BY-6: Lanjutkan pembayaran membuka instruksi QRIS yang sama; Ganti metode menutup instruksi lama dan membuka halaman VA baru (US-1921 AC6, CR-061)", async () => {
  const panel = panelBayar(halamanA);
  await panel.getByRole("button", { name: "Lanjutkan pembayaran" }).click();
  await halamanA.waitForURL(RUTE_SIMULASI);
  expect(RUTE_SIMULASI.exec(new URL(halamanA.url()).pathname)?.[1]).toBe(referensiAktif);
  await expect(halamanA.getByRole("heading", { level: 2, name: "Bayar dengan QRIS" })).toBeVisible();
  await expect(halamanA.getByRole("img", { name: /Kode QR simulasi/ })).toBeVisible();
  await pasDiPonsel(halamanA);
  await cuplik(halamanA, "bayar-04-simulasi-qris");

  await halamanA.goto(`${E2E.korporat()}/tagihan/${idInvoice}`);
  await panelBayar(halamanA).getByRole("button", { name: "Ganti metode pembayaran" }).click();
  await expect(halamanA.getByRole("heading", { level: 3, name: "Ganti metode pembayaran" })).toBeFocused();
  await expect(halamanA.getByText("Instruksi sebelumnya akan dibatalkan")).toBeVisible();
  await panelBayar(halamanA).getByRole("radio", { name: new RegExp(`^${metode.namaVa}`) }).check();
  await panelBayar(halamanA).getByRole("button", { name: `Ganti dan bayar ${rupiah(TOTAL_INVOICE + BIAYA_VA_BARU)}` }).click();
  await halamanA.waitForURL(RUTE_SIMULASI);
  const baru = RUTE_SIMULASI.exec(new URL(halamanA.url()).pathname)?.[1] ?? "";
  expect(baru).not.toBe(referensiAktif);
  await expect(halamanA.getByRole("heading", { level: 2, name: `Bayar dengan Virtual Account ${metode.bankVa}` })).toBeVisible();
  expect(percobaanInvoice(idInvoice)).toBe("cancelled=1,failed=1,instruction_issued=1");
  // Instruksi QRIS lama tidak dapat lagi "dibayar" lewat halaman simulasi.
  const lama = await bff(halamanA, "POST", `/v1/corporate/payment-simulations/${referensiAktif}/outcomes`, { outcome: "paid" });
  expect(lama.status, lama.teks).toBe(409);
  expect(rc(lama.teks)).toBe(RC.konflikStatus);
  expect(idPercobaanAktif).not.toBe("");
});

test("BY-7: pembayaran berhasil melunasi invoice otomatis, pesanan Lunas menunggu jadwal, satu tangkapan, email ke HR aktif A saja, E-08/E-09 bertenant; hasil diulang ditolak tanpa efek dan invoice tidak dapat dibayar lagi (US-1922 AC1, AC2; US-1921 AC4)", async () => {
  const referensi = RUTE_SIMULASI.exec(new URL(halamanA.url()).pathname)?.[1] ?? "";
  await halamanA.getByRole("button", { name: "Simulasikan pembayaran berhasil" }).click();
  await expect(halamanA.getByText("Pembayaran simulasi diterima dan invoice berstatus Lunas.")).toBeVisible();
  const rincian = halamanA.getByRole("region", { name: "Rincian pembayaran" });
  await expect(nilai(rincian, "Status pembayaran")).toHaveText("Pembayaran diterima");
  await cuplik(halamanA, "bayar-05-simulasi-berhasil");

  const ulang = await bff(halamanA, "POST", `/v1/corporate/payment-simulations/${referensi}/outcomes`, { outcome: "paid" });
  expect(ulang.status, ulang.teks).toBe(409);
  expect(rc(ulang.teks)).toBe(RC.konflikStatus);

  await halamanA.getByRole("link", { name: `Kembali ke invoice ${nomorInvoice}` }).click();
  await expect(halamanA.locator(".kp-baris-status")).toContainText("Lunas");
  const panel = panelBayar(halamanA);
  await expect(nilai(panel.locator('dl[aria-label="Pembayaran terakhir"]'), "Status pembayaran")).toHaveText("Pembayaran diterima");
  await expect(panel.getByRole("radio")).toHaveCount(0);
  await expect(panel.getByRole("button", { name: /^Bayar|Lanjutkan|Ganti/ })).toHaveCount(0);
  await pasDiPonsel(halamanA);
  await cuplik(halamanA, "bayar-06-invoice-lunas");
  await halamanA.goto(`${E2E.korporat()}/tagihan`);
  await expect(halamanA.getByRole("row").filter({ hasText: nomorInvoice })).toContainText("Lunas");
  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}`);
  await expect(halamanA.getByText("Lunas, menunggu jadwal").first()).toBeVisible();

  // Invoice Lunas tidak menawarkan metode dan menolak percobaan baru 3153 tanpa efek (AC4).
  const p = await pilihanBayar(halamanA, idInvoice);
  expect(p.payable).toBe(false);
  expect(p.methods).toEqual([]);
  const lagi = await bff(halamanA, "POST", `/v1/corporate/invoices/${idInvoice}/payment-attempts`, {
    idempotency_key: uuidv7(),
    method_code: "QRIS",
    payment_method_fee_id: uuidv7(),
    fee_idr: 0,
  });
  expect(lagi.status, lagi.teks).toBe(409);
  expect(rc(lagi.teks)).toBe(RC.invoiceTidakDapatDibayar);
  expect(percobaanInvoice(idInvoice)).toBe("cancelled=1,captured=1,failed=1");

  // Basis data: invoice Lunas, pesanan Lunas menunggu jadwal, tepat satu tangkapan sebesar total invoice.
  expect(sql(E2E.dbSuperuser(), "SELECT status FROM app.b2b_invoice_state WHERE b2b_invoice_id = :'id'", { id: idInvoice })).toBe("paid");
  expect(sql(E2E.dbSuperuser(), "SELECT status FROM app.corporate_order_state WHERE corporate_order_id = :'id'", { id: idPesanan })).toBe("paid_awaiting_schedule");
  expect(
    sql(E2E.dbSuperuser(), "SELECT count(*)::text || '|' || coalesce(sum(invoice_amount_idr), 0)::text FROM app.b2b_payment_capture WHERE b2b_invoice_id = :'id'", { id: idInvoice }),
  ).toBe(`1|${String(TOTAL_INVOICE)}`);
  // Email "invoice lunas": tepat satu job per HR aktif perusahaan A, tidak ada untuk HR B (US-1922 AC1, AC2).
  const akunHr = (email: string): string => sql(E2E.dbSuperuser(), "SELECT id::text FROM app.account WHERE email = :'email' AND status = 'active'", { email });
  const kunci = sql(
    E2E.dbSuperuser(),
    "SELECT dedupe_key FROM app.job WHERE job_type = 'notification_corporate_email' AND dedupe_key LIKE :'pola' ORDER BY dedupe_key",
    { pola: `notification_corporate_email:corporate_invoice_paid:${idInvoice}:%` },
  )
    .split("\n")
    .filter((k) => k !== "");
  expect(kunci).toEqual([`notification_corporate_email:corporate_invoice_paid:${idInvoice}:${akunHr(hrA.email)}`]);
  expect(
    sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.job WHERE job_type = 'notification_corporate_email' AND dedupe_key LIKE :'pola'", {
      pola: `notification_corporate_email:%:%:${akunHr(hrB.email)}`,
    }),
  ).toBe("0");

  // Audit: E-08 invoice Lunas dan E-09 pesanan terbayar, masing-masing sekali, bertenant A.
  await tungguRelayAudit();
  const idA = sql(E2E.dbSuperuser(), "SELECT id::text FROM app.corporate_client WHERE nib = :'nib' AND deleted_at IS NULL", { nib: perusahaanA.nib });
  const hitung = (kode: string, aksi: string, objek: string): string =>
    sqlAudit(
      `SELECT count(*) FROM audit.audit_event
        WHERE event_code = :'kode' AND action_name = :'aksi' AND outcome = 'success' AND object_id = :'objek' AND tenant_id = :'tenant'`,
      { kode, aksi, objek, tenant: idA },
    );
  expect(hitung("e_08", "b2b_invoice_paid", idInvoice)).toBe("1");
  expect(hitung("e_09", "corporate_order_paid", idPesanan)).toBe("1");
  // Referensi pembayaran dan tautan halaman bayar tidak masuk audit.
  const isiAudit = sqlAudit("SELECT coalesce(string_agg((to_jsonb(e) - 'prev_hash' - 'event_hash')::text, E'\\n'), '') FROM audit.audit_event e");
  expect(isiAudit).not.toContain(referensi);
  expect(isiAudit).not.toContain("simulasi-pembayaran");
});
