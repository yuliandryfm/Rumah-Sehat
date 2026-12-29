// E2E Beranda staf Back Office dengan API opsi B (CR-055, KEPUTUSAN-1577/1583/1584, TD-593): jumlah antrean persis,
// kartu "Keputusan Anda, 7 hari", kartu "Invoice lewat jatuh tempo" (Keuangan dengan tautan ke daftar berfilter, Super
// Admin tanpa tautan), dan hitungan tab dimuat ulang setelah keputusan. Data sintetis dari fixture E2E yang sudah ada.
//
// Cuplikan layar (opsional): E2E_CUPLIKAN=<direktori lokal> bash scripts/e2e-korporat.sh backoffice-beranda.spec.ts
// Antrean verifikasi identitas pasien (alur aplikasi mobile, di luar repo ini) memakai respons BFF tiruan lewat
// `page.route` hanya untuk cuplikan Verifikator; semua uji perilaku di bawah memakai backend sungguhan.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { jeda, masuk, pngSintetis } from "./lib/alur.ts";
import { buatAdmin } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { perusahaanAktifSql, type PerusahaanUji } from "./lib/mutasi.ts";
import { invoiceLewatJatuhTempo, type InvoiceLama } from "./lib/tagihan.ts";

const DIR = process.env["E2E_CUPLIKAN"] ?? "";

test.describe.configure({ mode: "serial" });

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

const konteks: BrowserContext[] = [];

async function halamanBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: true, locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  konteks.push(k);
  return k.newPage();
}

/** Foto halaman penuh di dua lebar (hanya bila E2E_CUPLIKAN diisi); font isi diganti Liberation Sans seperti cuplikan lain. */
async function foto(p: Page, nama: string): Promise<void> {
  if (DIR === "") return;
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' });
  await p.evaluate(() => document.fonts.ready);
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await p.evaluate(() => {
      window.scrollTo(0, 0);
    });
    await jeda(500);
    await p.screenshot({ path: `${DIR}/${nama}-${l.label}.png`, fullPage: true });
  }
  await p.setViewportSize({ width: 1440, height: 900 });
}

/** 4 digit terakhir rekening pengirim (sintetis; dibentuk dari angka agar tidak terbaca sebagai kode respons). */
const AKHIR_REKENING = String(918).padStart(4, "0");
const NAMA = ["Citra", "Sari", "Budi", "Dewi", "Eko", "Fitri", "Gilang", "Indra", "Hana", "Joko"];
const MENIT_LALU = [379, 342, 300, 251, 198, 160, 122, 75, 41, 12];
const amplop = (data: unknown) => JSON.stringify({ data, metadata: { correlation_id: "beranda" } });

/** Respons BFF tiruan untuk Beranda Verifikator (antrean identitas dan tiga ringkasan), hanya untuk cuplikan. */
async function tiruVerifikator(p: Page): Promise<void> {
  const items = NAMA.map((n, i) => ({
    identity_verification_request_id: `0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a${String(10 + i)}`,
    care_recipient_id: `0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f2b${String(10 + i)}`,
    full_name: `${n} Contoh Datauji`,
    birth_date: "1990-01-01",
    sex: i % 2 === 0 ? "female" : "male",
    document_type: i % 3 === 1 ? "kk" : "ktp",
    is_account_owner: i % 2 === 0,
    nik_last4: String(1001 + i * 7).padStart(4, "0"),
    trigger_type: "document_submitted",
    submitted_at: new Date(Date.now() - (MENIT_LALU[i] ?? 0) * 60_000).toISOString(),
  }));
  const hari = (selisih: number) => new Date(Date.now() - selisih * 86_400_000 + 7 * 3_600_000).toISOString().slice(0, 10);
  await p.route(/\/bff\/backoffice\/v1\/identity-verifications(\?.*)?$/, (r) =>
    r.fulfill({ contentType: "application/json", body: amplop({ items, has_more: false, next_cursor: null }) }),
  );
  await p.route("**/bff/backoffice/v1/work-queue-summary", (r) =>
    r.fulfill({
      contentType: "application/json",
      body: amplop({
        as_of: AS_OF.toISOString(),
        queues: [
          { queue: "identity_verification", waiting_count: 47, oldest_waiting_since: items[0]?.submitted_at },
          { queue: "corporate_verification", waiting_count: 3, oldest_waiting_since: new Date(Date.now() - 26 * 3_600_000).toISOString() },
          { queue: "corporate_access_recovery_intake", waiting_count: 25, oldest_waiting_since: new Date(Date.now() - 5 * 3_600_000).toISOString() },
          { queue: "corporate_access_recovery_new", waiting_count: 23, oldest_waiting_since: new Date(AS_OF.getTime() - 3 * 3_600_000).toISOString() },
          { queue: "corporate_access_recovery_approval", waiting_count: 1, oldest_waiting_since: new Date(Date.now() - 3 * 3_600_000).toISOString() },
        ],
      }),
    }),
  );
  // TD-596/bo33: antrean `new` = 23 (halaman pertama tab "Baru" hanya memuat sebagian, has_more); intake 25 = 23 Baru + 2
  // sudah diambil (Menunggu verifikasi).
  await p.route(/\/bff\/backoffice\/v1\/corporate-access-recovery-requests\?.*status=new/, (r) =>
    r.fulfill({
      contentType: "application/json",
      body: amplop({
        items: [{ request_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f3c10", corporate_legal_name: "PT Contoh Datauji", created_at: new Date(AS_OF.getTime() - 3 * 3_600_000).toISOString() }],
        has_more: true,
        next_cursor: "kursor-uji",
      }),
    }),
  );
  await p.route("**/bff/backoffice/v1/me/decision-summary", (r) =>
    r.fulfill({
      contentType: "application/json",
      body: amplop({
        total: 46,
        dates: [6, 5, 4, 3, 2, 1, 0].map(hari),
        daily_totals: [6, 9, 12, 4, 0, 1, 14],
        series: [
          { decision_type: "identity_verification", daily_counts: [4, 6, 9, 3, 0, 1, 11], total: 34 },
          { decision_type: "corporate_verification", daily_counts: [2, 3, 3, 1, 0, 0, 3], total: 12 },
          { decision_type: "corporate_access_recovery", daily_counts: [0, 0, 0, 0, 0, 0, 0], total: 0 },
        ],
      }),
    }),
  );
}

/** Waktu server tiruan `as_of` (TD-596): 7 menit sebelum test, supaya jam "Data diperbarui" terbukti dari server. */
const AS_OF = new Date(Date.now() - 7 * 60_000);
const jamWibUji = (d: Date) =>
  `${new Intl.DateTimeFormat("id-ID", { timeZone: "Asia/Jakarta", hour: "2-digit", minute: "2-digit", hourCycle: "h23" }).format(d)} WIB`;

let a: PerusahaanUji;
let b: PerusahaanUji;
let invA: InvoiceLama;
let k1: Page;
let k2: Page;
let kSuper: Page;

test.beforeAll(async ({ browser }) => {
  test.setTimeout(600_000);
  pasangTarifPpn(1_100);
  const paket = buatPaket({ awalan: "Beranda", hargaRekanan: 300_000, marginBp: 1_000, min: 1, maks: 500, onsite: true });
  a = perusahaanAktifSql("Sinar");
  b = perusahaanAktifSql("Arunika");
  invA = invoiceLewatJatuhTempo(a.nib, a.emailHr, paket.namaLayanan, 40, 30);
  invoiceLewatJatuhTempo(b.nib, b.emailHr, paket.namaLayanan, 25, 0); // jatuh tempo hari ini: belum lewat
  const [f1, f2, sa] = [await buatAdmin("keuangan-beranda-1", ["finance"]), await buatAdmin("keuangan-beranda-2", ["finance"]), await buatAdmin("super-beranda", ["super_admin"])];
  k1 = await halamanBaru(browser);
  await masuk(k1, E2E.backoffice(), f1.akun);
  k2 = await halamanBaru(browser);
  await masuk(k2, E2E.backoffice(), f2.akun);
  kSuper = await halamanBaru(browser);
  await masuk(kSuper, E2E.backoffice(), sa.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("BERANDA-1: Keuangan: kartu invoice lewat jatuh tempo (hanya yang benar-benar lewat), tautan ke daftar berfilter overdue", async () => {
  await k1.goto(`${E2E.backoffice()}/aplikasi/korporat`);
  const kartu = k1.getByRole("region", { name: "Invoice lewat jatuh tempo" });
  await expect(kartu).toContainText(invA.nomor);
  await expect(kartu).toContainText("16 hari lewat"); // terbit 30 hari lalu, jatuh tempo 14 hari sesudah terbit
  const tautan = kartu.getByRole("link", { name: /Lihat semua/ });
  await expect(tautan).toHaveAttribute("href", "/invoice-korporat?status=overdue");
  await tautan.click();
  await k1.waitForURL(/\/invoice-korporat\?status=overdue$/);
  await expect(k1.getByText(/Disaring menurut status/)).toContainText("Lewat jatuh tempo");
  await expect(k1.getByRole("table").getByRole("link", { name: invA.nomor })).toBeVisible();
  await expect(k1.getByRole("table").getByRole("row")).toHaveCount(2); // judul kolom + satu invoice lewat (yang jatuh tempo hari ini tersaring)
});

test("BERANDA-2: Keuangan: persetujuan mutasi memuat ulang hitungan tab dan menambah keputusan penyetuju", async () => {
  test.setTimeout(600_000);
  await k1.goto(`${E2E.backoffice()}/mutasi-bank/catat`);
  await k1.getByLabel("Referensi bank").fill(`MLN-BERANDA-${String(Date.now()).slice(-6)}`);
  await k1.getByLabel("Nominal (Rp)").fill(String(invA.total));
  await k1.getByLabel("Nama pengirim").fill(a.nama.toUpperCase());
  await k1.getByLabel("4 digit terakhir rekening pengirim").fill(AKHIR_REKENING);
  await k1.getByLabel("Berita transfer (opsional)").fill(invA.nomor);
  await k1.getByLabel("Berkas bukti transfer").setInputFiles({ name: "bukti-transfer.png", mimeType: "image/png", buffer: pngSintetis(92) });
  await k1.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }).click();
  await k1.waitForURL(/\/mutasi-bank\/[0-9a-f-]{36}\?baru=1$/);

  await k2.goto(`${E2E.backoffice()}/aplikasi/umum`);
  const kartu = k2.getByRole("region", { name: "Persetujuan Keuangan" });
  await expect(kartu.locator(".bo-q__besar")).toHaveText("1menunggu");
  await expect(k2.getByRole("link", { name: "Persetujuan Keuangan, 1 menunggu" })).toBeVisible();
  const sebelum = k2.getByRole("region", { name: "Keputusan Anda, 7 hari" });
  await expect(sebelum.locator(".bo-q__besar")).toHaveText("0");

  await k2.getByRole("link", { name: "Persetujuan Keuangan, 1 menunggu" }).click();
  await k2.getByRole("list", { name: "Menunggu persetujuan" }).getByRole("button").first().click();
  await k2.getByLabel(/Saya sudah mencocokkan rekening tujuan/).check();
  await k2.getByRole("button", { name: "Setujui" }).click();
  await expect(k2.getByText(/Mutasi .* disetujui\./)).toBeVisible();
  // TD-593: hitungan tab dimuat ulang tanpa memuat ulang halaman.
  await expect(k2.getByRole("link", { name: "Persetujuan Keuangan", exact: true })).toBeVisible();

  await k2.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await expect(k2.getByRole("region", { name: "Keputusan Anda, 7 hari" }).locator(".bo-q__besar")).toHaveText("1");
  await expect(k2.getByRole("region", { name: "Keputusan Anda, 7 hari" })).toContainText("Persetujuan Keuangan1");
  await foto(k2, "02-beranda-keuangan");
  // TD-596: di ponsel sel Keuangan (dua kolom) bergaris hanya di antara sel: baris pertama tanpa garis atas yang menumpuk
  // di bawah judul kartu, sel ketiga mengisi lebar penuh sehingga garis pemisahnya tidak terputus.
  await k2.setViewportSize({ width: 390, height: 844 });
  const sel = await k2.locator(".bo-fin > div").evaluateAll((el) =>
    el.map((e) => ({ atas: getComputedStyle(e).borderTopWidth, lebar: Math.round(e.getBoundingClientRect().width), dl: Math.round(e.parentElement?.getBoundingClientRect().width ?? 0) })),
  );
  expect(sel.map((x) => x.atas)).toEqual(["0px", "0px", "1px"]);
  expect(sel[2]?.lebar).toBe(sel[2]?.dl);
  await k2.setViewportSize({ width: 1440, height: 900 });
});

test("BERANDA-3: Super Admin: ringkasan invoice tanpa tautan ke daftar, tanpa kartu Keuangan, keputusan sendiri nol", async () => {
  await kSuper.goto(`${E2E.backoffice()}/aplikasi/korporat`);
  const kartu = kSuper.getByRole("region", { name: "Invoice lewat jatuh tempo" });
  await expect(kartu).toContainText(invA.nomor);
  await expect(kartu.getByRole("link")).toHaveCount(0);
  await expect(kSuper.locator('a[href^="/invoice-korporat"]')).toHaveCount(0);
  await expect(kSuper.getByRole("region", { name: "Keuangan", exact: true })).toHaveCount(0);
  await expect(kSuper.getByRole("region", { name: "Keputusan Anda, 7 hari" })).toBeVisible();
  await foto(kSuper, "03-beranda-super-admin");
});

test("BERANDA-4: Verifikator: Beranda (cuplikan dengan data tiruan; tanpa kartu Keuangan dan invoice)", async ({ browser }) => {
  const v = await buatAdmin("verifikator-beranda", ["verifier", "customer_service"]);
  const p = await halamanBaru(browser);
  await tiruVerifikator(p);
  await masuk(p, E2E.backoffice(), v.akun);
  await p.goto(`${E2E.backoffice()}/aplikasi/pasien`);
  const kartu = p.getByRole("region", { name: "Verifikasi identitas" });
  await expect(kartu.locator(".bo-q__besar")).toHaveText("47menunggu");
  await expect(p.getByRole("region", { name: "Keputusan Anda, 7 hari" })).toBeVisible();
  // CR-063: Beranda per aplikasi; antrean perusahaan ada di Web Korporat, bukan di Aplikasi Pasien.
  await expect(p.getByRole("region", { name: "Verifikasi perusahaan" })).toHaveCount(0);
  await expect(p.getByRole("region", { name: "Invoice lewat jatuh tempo" })).toHaveCount(0);
  await expect(p.getByRole("region", { name: "Keuangan", exact: true })).toHaveCount(0);
  await foto(p, "01-beranda-verifikator");
  await p.goto(`${E2E.backoffice()}/aplikasi/korporat`);
  await expect(p.getByRole("region", { name: "Verifikasi perusahaan" }).locator(".bo-q__besar")).toHaveText("3siap diverifikasi");
  // TD-596/bo33: angka kartu Pemulihan = jumlah persis antrean `new` (isi tab Baru, tujuan "Buka antrean"), bukan "1+";
  // Terlama dihitung terhadap as_of server (3 j), bukan jam peramban; yang sudah diambil disebut terpisah.
  const pemulihan = p.getByRole("region", { name: "Pemulihan akses HR" });
  await expect(pemulihan.locator(".bo-q__besar")).toHaveText("23permintaan");
  await expect(pemulihan.locator(".bo-q__lama")).toHaveText("Terlama 3 j 00 m · tab Baru · 2 lagi di tab Menunggu verifikasi");
  await expect(p.locator(".bo-sebaran__atas")).toHaveText(/pekerjaan menunggu di 2 antrean Anda$/);
  // TD-596: "Data diperbarui" memakai as_of server, bukan jam peramban.
  await expect(p.locator(".bo-langsung b")).toHaveText(jamWibUji(AS_OF));
  await foto(p, "04-beranda-verifikator-korporat");
  await expect(p.getByRole("region", { name: "Verifikasi identitas" })).toHaveCount(0);
});
