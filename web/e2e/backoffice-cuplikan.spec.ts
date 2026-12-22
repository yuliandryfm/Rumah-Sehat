// Cuplikan layar Back Office untuk tinjauan visual redesign arah 4 hijau (CR-055 paket 1; pilihan owner Telegram
// 2026-12-08 05:50 UTC). Bukan uji perilaku: tidak menambah atau mengganti asersi spesifikasi lain; hanya berjalan bila
// E2E_CUPLIKAN=<direktori lokal> diisi, selain itu dilewati.
//
// Pakai: E2E_CUPLIKAN=/jalur/absolut bash scripts/e2e-korporat.sh backoffice-cuplikan.spec.ts
//
// Setiap layar difoto penuh pada lebar desktop 1440 dan ponsel 390. Data seluruhnya sintetis: perusahaan, invoice, dan
// mutasi dibuat lewat fixture E2E yang sudah ada (lib/mutasi.ts, lib/tagihan.ts, lib/katalog.ts) dan formulir Catat
// mutasi; antrean verifikasi identitas pasien (alur aplikasi mobile, di luar repo ini) diisi dengan respons BFF tiruan
// lewat `page.route` (hanya tampilan; nama dari mockup `docs/design/backoffice-2026-12/arah-4-hijau/arah-4-hijau.html`,
// NIK berawalan 99 yang bukan kode wilayah). Rahasia uji tidak pernah tampil (halaman Keycloak tidak difoto).

import { expect, test, type Browser, type BrowserContext, type Locator, type Page } from "@playwright/test";
import { jeda, masuk, pngSintetis } from "./lib/alur.ts";
import { buatAdmin } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { perusahaanAktifSql, type PerusahaanUji } from "./lib/mutasi.ts";
import { invoiceLewatJatuhTempo, type InvoiceLama } from "./lib/tagihan.ts";

const DIR = process.env["E2E_CUPLIKAN"] ?? "";

test.describe.configure({ mode: "serial" });
test.skip(DIR === "", "cuplikan tinjauan visual: isi E2E_CUPLIKAN=<direktori>");

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

const konteks: BrowserContext[] = [];

async function konteksBaru(browser: Browser): Promise<Page> {
  // bypassCSP: unggah bukti ke object storage uji http (TD-190) dan gaya font cuplikan di bawah.
  const k = await browser.newContext({ bypassCSP: true, locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  konteks.push(k);
  return k.newPage();
}

/**
 * Foto halaman penuh di dua lebar. Di dalam image Playwright `system-ui` jatuh ke font tanpa huruf tebal; khusus
 * cuplikan tumpukan font isi (`--f-sans`) diganti Liberation Sans (pola korporat-cuplikan.spec.ts). Judul tetap
 * Instrument Sans lokal (`--f-heading`).
 */
async function foto(p: Page, nama: string, tunggu?: Locator): Promise<void> {
  if (tunggu !== undefined) await expect(tunggu.first()).toBeVisible();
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

const h1 = (p: Page, nama?: string | RegExp) => p.getByRole("heading", { level: 1, ...(nama === undefined ? {} : { name: nama }) });

/** 4 digit terakhir rekening pengirim (sintetis; dibentuk dari angka agar tidak terbaca sebagai kode respons). */
const AKHIR_REKENING = String(918).padStart(4, "0");
const NAMA = ["Citra", "Sari", "Budi", "Dewi", "Eko", "Fitri", "Gilang", "Indra", "Hana", "Joko"];
const MENIT_LALU = [379, 342, 300, 251, 198, 160, 122, 75, 41, 12];

/** Antrean verifikasi identitas tiruan (bentuk QueueItemDto), terlama dulu. */
function antreanIdentitas(): Record<string, string | boolean>[] {
  return NAMA.map((n, i) => ({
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
}

/** Respons BFF tiruan untuk antrean, detail, dan alasan tolak verifikasi identitas (amplop ADR-034). */
async function tiruIdentitas(p: Page): Promise<void> {
  const items = antreanIdentitas();
  const amplop = (data: unknown) => JSON.stringify({ data, metadata: { correlation_id: "cuplikan" } });
  await p.route("**/bff/backoffice/v1/identity-verification-reasons", (r) =>
    r.fulfill({
      contentType: "application/json",
      body: amplop({ items: [{ code: "photo_unreadable", label: "Foto dokumen tidak terbaca", removed: false }] }),
    }),
  );
  await p.route(/\/bff\/backoffice\/v1\/identity-verifications(\?.*)?$/, (r) =>
    r.fulfill({ contentType: "application/json", body: amplop({ items, has_more: false, next_cursor: null }) }),
  );
  await p.route(/\/bff\/backoffice\/v1\/identity-verifications\/[0-9a-f-]{36}$/, (r) => {
    const id = new URL(r.request().url()).pathname.split("/").pop() ?? "";
    const i = items.find((x) => x["identity_verification_request_id"] === id) ?? items[0];
    // KEPUTUSAN-1960 (US-201 AC4): detail memuat `relationship` dan `account_owner` (null untuk pemilik akun); tiruan
    // tanpa keduanya membuat layar detail galat (TD-1043, temuan sapuan spec Back Office).
    const pemilik = i?.["is_account_owner"] === true;
    return r.fulfill({
      contentType: "application/json",
      body: amplop({
        ...i,
        nik: `990000000000${typeof i?.["nik_last4"] === "string" ? i["nik_last4"] : String(0).repeat(4)}`,
        status: "pending",
        can_decide: true,
        decided_at: null,
        rejection_reason: null,
        relationship: pemilik ? null : "child",
        account_owner: pemilik ? null : { full_name: "Lestari Contoh Datauji", birth_date: "1985-04-12", identity_status: "approved" },
      }),
    });
  });
}

let a: PerusahaanUji;
let b: PerusahaanUji;
let invA: InvoiceLama;
let k1: Page;
let k2: Page;
let idMutasi = "";

test.beforeAll(async ({ browser }) => {
  test.setTimeout(600_000);
  pasangTarifPpn(1_100);
  const paket = buatPaket({ awalan: "Cuplikan", hargaRekanan: 300_000, marginBp: 1_000, min: 1, maks: 500, onsite: true });
  a = perusahaanAktifSql("Sinar");
  b = perusahaanAktifSql("Arunika");
  invA = invoiceLewatJatuhTempo(a.nib, a.emailHr, paket.namaLayanan, 40, 30);
  invoiceLewatJatuhTempo(b.nib, b.emailHr, paket.namaLayanan, 25, 0);
  const [f1, f2] = [await buatAdmin("keuangan-cuplikan-1", ["finance"]), await buatAdmin("keuangan-cuplikan-2", ["finance"])];
  k1 = await konteksBaru(browser);
  await masuk(k1, E2E.backoffice(), f1.akun);
  k2 = await konteksBaru(browser);
  await masuk(k2, E2E.backoffice(), f2.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("BO-1: Verifikator: Beranda, antrean verifikasi identitas, layar keputusan", async ({ browser }) => {
  const v = await buatAdmin("verifikator-cuplikan", ["verifier", "customer_service"]);
  const p = await konteksBaru(browser);
  await tiruIdentitas(p);
  await masuk(p, E2E.backoffice(), v.akun);
  await p.goto(`${E2E.backoffice()}/aplikasi/pasien`);
  await foto(p, "01-beranda-verifikator", p.getByRole("region", { name: "Verifikasi identitas" }).locator(".bo-q__besar"));
  await p.goto(`${E2E.backoffice()}/verifikasi`);
  await foto(p, "02-antrean-verifikasi", p.getByRole("table"));
  await p.getByRole("button", { name: "Periksa pengajuan Citra Contoh Datauji" }).click();
  await foto(p, "03-detail-verifikasi", h1(p, "Citra Contoh Datauji"));
});

test("BO-2: Keuangan: catat mutasi, daftar dan detail mutasi, invoice, persetujuan, Beranda", async () => {
  test.setTimeout(600_000);
  await k1.goto(`${E2E.backoffice()}/mutasi-bank/catat`);
  await expect(h1(k1, "Catat mutasi")).toBeVisible();
  await expect(k1.getByLabel("Rekening tujuan")).toHaveValue(/•••• 0000$/);
  await k1.getByLabel("Referensi bank").fill(`MLN-CUPLIKAN-${String(Date.now()).slice(-6)}`);
  await k1.getByLabel("Nominal (Rp)").fill(String(invA.total));
  await k1.getByLabel("Nama pengirim").fill(a.nama.toUpperCase());
  await k1.getByLabel("4 digit terakhir rekening pengirim").fill(AKHIR_REKENING);
  await k1.getByLabel("Berita transfer (opsional)").fill(invA.nomor);
  await k1.getByLabel("Berkas bukti transfer").setInputFiles({ name: "bukti-transfer.png", mimeType: "image/png", buffer: pngSintetis(91) });
  await foto(k1, "04-catat-mutasi", h1(k1, "Catat mutasi"));
  await k1.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }).click();
  await k1.waitForURL(/\/mutasi-bank\/[0-9a-f-]{36}\?baru=1$/);
  idMutasi = /\/mutasi-bank\/([0-9a-f-]{36})/.exec(k1.url())?.[1] ?? "";
  await k1.goto(`${E2E.backoffice()}/mutasi-bank/${idMutasi}`);
  await foto(k1, "05-detail-mutasi", h1(k1));

  await k2.goto(`${E2E.backoffice()}/persetujuan-keuangan`);
  await foto(k2, "06-persetujuan-keuangan", k2.getByRole("list", { name: "Menunggu persetujuan" }));
  await k2.getByRole("list", { name: "Menunggu persetujuan" }).getByRole("button").first().click();
  await foto(k2, "07-persetujuan-dipilih", k2.getByRole("button", { name: "Setujui" }));
  await k2.getByRole("button", { name: "Setujui" }).click();
  await k2.getByLabel(/Saya sudah mencocokkan rekening tujuan/).check();
  await k2.getByRole("button", { name: "Setujui" }).click();
  await expect(k2.getByText(/Mutasi .* disetujui\./)).toBeVisible();

  await k1.goto(`${E2E.backoffice()}/mutasi-bank`);
  await foto(k1, "08-mutasi-bank", k1.getByRole("table"));
  await k1.goto(`${E2E.backoffice()}/mutasi-bank/${idMutasi}/alokasi`);
  await expect(k1.getByLabel("Memuat invoice")).toHaveCount(0);
  await foto(k1, "09-alokasi", h1(k1, "Alokasikan ke invoice"));
  await k1.goto(`${E2E.backoffice()}/invoice-korporat`);
  await foto(k1, "10-invoice-korporat", k1.getByRole("table"));
  await k1.getByRole("table").getByRole("link").first().click();
  await k1.waitForURL(/\/invoice-korporat\/[^/]+$/);
  await foto(k1, "11-detail-invoice", h1(k1));
  await k1.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await foto(k1, "12-beranda-keuangan", k1.getByRole("region", { name: "Keuangan" }).locator("dl"));
});

test("BO-3: halaman status dan menu lain (layar tanpa akses, admin)", async () => {
  await k1.goto(`${E2E.backoffice()}/verifikasi`);
  await foto(k1, "13-verifikasi-tanpa-akses", h1(k1));
  await k1.goto(`${E2E.backoffice()}/halaman-yang-tidak-ada`);
  await foto(k1, "14-tidak-ditemukan", h1(k1));
});
