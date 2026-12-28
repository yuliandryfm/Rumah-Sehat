// TD-854 (cari pesanan menurut nomor + tab status dengan jumlah, toolbar mockup pesanan TD-501) di peramban sungguhan:
// HR perusahaan A melihat tab status dengan jumlah dari server (Semua, Menunggu pembayaran, Lunas, menunggu jadwal,
// Terjadwal, Selesai, Dibatalkan), memilih tab (saringan dikirim ke server), mencari nomor di dalam tab, dan tidak pernah
// melihat pesanan atau jumlah perusahaan B; masukan status/nomor yang tidak sah, mirip injeksi, atau terlalu panjang
// ditolak 422 tanpa data (negatif T1, ADR-028).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh korporat-pesanan-daftar.spec.ts` (stack sekali pakai;
// KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Skenario berurutan dan berbagi keadaan, mode serial. Data
// sintetis: perusahaan lewat alur daftar + verifikasi, peserta/pesanan/nomor lewat fixture SQL superuser
// (lib/peserta-pesanan.ts; pola KEPUTUSAN-970/974/976). Cuplikan desktop 1440 dan ponsel 390 hanya bila
// `E2E_CUPLIKAN=<direktori lokal>` diisi (lib/cuplikan.ts).

import { randomBytes } from "node:crypto";
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { LABEL_DOKUMEN, aktivasiDariEmail, dataPerusahaan, daftarPerusahaan, masuk, masukPertama, unggahDokumen, type DataPerusahaan } from "./lib/alur.ts";
import { bff, rc } from "./lib/bff.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin, passwordAcak, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";
import { buatGrupPeserta, pesananBerisiPeserta } from "./lib/peserta-pesanan.ts";

test.describe.configure({ mode: "serial" });

/** Alfabet nomor pesanan (KEPUTUSAN-1883: 32 karakter, tanpa I, L, O, U). */
const ALFABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let halamanA: Page;
let halamanB: Page;
/** Nomor pesanan A per status (dua Menunggu pembayaran). */
const nomorA: Record<string, string[]> = {};
let idPesananB = "";
let nomorB = "";

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

/** Perusahaan Aktif dengan satu HR yang sudah masuk (persiapan, bukan skenario; alurnya diuji di korporat-cr021). */
async function perusahaanAktif(browser: Browser, verifikator: Page, huruf: string): Promise<{ data: DataPerusahaan; halaman: Page }> {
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
  return { data, halaman: p };
}

/** Nomor `PK-<tanggal WIB hari ini>-XXXXXX` untuk pesanan fixture (CHECK ck_co_number_date memakai created_at baris nomor). */
function beriNomor(pesanan: string): string {
  const akhiran = [...randomBytes(6)].map((b) => ALFABET[b % 32] ?? "0").join("");
  return sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.corporate_order_number (id, corporate_order_id, corporate_client_id, order_number)
       SELECT uuidv7(), id, corporate_client_id, 'PK-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || :'akhiran'
         FROM app.corporate_order WHERE id = :'pesanan'::uuid
     RETURNING order_number`,
    { pesanan, akhiran },
  ).trim();
}

/** Grup tab status di daftar pesanan. */
function tab(p: Page) {
  return p.getByRole("group", { name: "Saring pesanan menurut status" });
}

/** Tombol tab yang namanya diawali `label` (nama aksesibel = label + jumlah + "pesanan"). */
function tombolTab(p: Page, label: string) {
  return tab(p).getByRole("button", { name: new RegExp(`^${label.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")} \\d`) });
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(1_800_000);
  const verifikator = await buatAdmin("verifikator-daftar-pesanan", ["verifier"]);
  const vp = await konteksBaru(browser);
  await masuk(vp, E2E.backoffice(), verifikator.akun);
  const a = await perusahaanAktif(browser, vp, "M");
  halamanA = a.halaman;
  const b = await perusahaanAktif(browser, vp, "N");
  halamanB = b.halaman;

  const pesertaA = buatGrupPeserta(a.data.nib, a.data.emailHr, "Daftar Pesanan A", 1).peserta[0] ?? "";
  for (const status of ["awaiting_payment", "awaiting_payment", "paid_awaiting_schedule", "scheduled", "completed", "cancelled"]) {
    const nomor = beriNomor(pesananBerisiPeserta(pesertaA, status));
    (nomorA[status] ??= []).push(nomor);
  }
  const pesertaB = buatGrupPeserta(b.data.nib, b.data.emailHr, "Daftar Pesanan B", 1).peserta[0] ?? "";
  idPesananB = pesananBerisiPeserta(pesertaB, "paid_awaiting_schedule");
  nomorB = beriNomor(idPesananB);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close();
});

test("PD-1: tab status menampilkan jumlah seluruh pesanan perusahaan sendiri; kaki tabel 1–6 dari 6 (TD-854)", async () => {
  await halamanA.goto(`${E2E.korporat()}/pesanan`);
  await expect(tab(halamanA).getByRole("button")).toHaveText([
    "Semua 6 pesanan",
    "Menunggu pembayaran 2 pesanan",
    "Lunas, menunggu jadwal 1 pesanan",
    "Terjadwal 1 pesanan",
    "Selesai 1 pesanan",
    "Dibatalkan 1 pesanan",
  ]);
  await expect(tombolTab(halamanA, "Semua")).toHaveAttribute("aria-pressed", "true");
  await expect(halamanA.getByText("Menampilkan 1–6 dari 6 pesanan")).toBeVisible();
  await expect(halamanA.getByRole("row").filter({ hasText: nomorB })).toHaveCount(0);
  await cuplik(halamanA, "pd-01-tab-semua");
});

test("PD-2: memilih tab hanya menampilkan pesanan berstatus itu; tab kosong punya pesan dan jalan kembali", async () => {
  await tombolTab(halamanA, "Menunggu pembayaran").click();
  await expect(tombolTab(halamanA, "Menunggu pembayaran")).toHaveAttribute("aria-pressed", "true");
  for (const n of nomorA["awaiting_payment"] ?? []) await expect(halamanA.getByRole("row").filter({ hasText: n })).toBeVisible();
  await expect(halamanA.getByRole("row").filter({ hasText: nomorA["completed"]?.[0] ?? "-" })).toHaveCount(0);
  await expect(halamanA.getByText("Menampilkan 1–2 dari 2 pesanan")).toBeVisible();
  await cuplik(halamanA, "pd-02-tab-menunggu-pembayaran");
  await tombolTab(halamanA, "Lunas, menunggu jadwal").click();
  await expect(halamanA.getByRole("row").filter({ hasText: nomorA["paid_awaiting_schedule"]?.[0] ?? "-" })).toBeVisible();
  await expect(halamanA.getByText("Menampilkan 1–1 dari 1 pesanan")).toBeVisible();
  // Jumlah tetap seluruh perusahaan saat tab dipilih (tidak ikut saringan).
  await expect(tombolTab(halamanA, "Semua")).toHaveText("Semua 6 pesanan");
});

test("PD-3: cari nomor di dalam tab; nomor dari status lain atau perusahaan lain = pesan kosong (TD-854, ADR-028)", async () => {
  const kotak = halamanA.getByRole("searchbox", { name: "Cari nomor pesanan" });
  const selesai = nomorA["completed"]?.[0] ?? "";
  await tombolTab(halamanA, "Selesai").click();
  await kotak.fill(selesai.slice(-6).toLowerCase());
  await kotak.press("Enter");
  await expect(halamanA.getByRole("row").filter({ hasText: selesai })).toBeVisible();
  await expect(halamanA.getByText("Menampilkan 1 pesanan yang cocok")).toBeVisible();
  // Nomor pesanan yang Menunggu pembayaran tidak ditemukan di tab Selesai.
  await kotak.fill(nomorA["awaiting_payment"]?.[0] ?? "");
  await kotak.press("Enter");
  await expect(halamanA.getByRole("heading", { name: "Tidak ada pesanan dengan nomor itu" })).toBeVisible();
  await expect(halamanA.getByText(/Pencarian hanya di status Selesai\./)).toBeVisible();
  await cuplik(halamanA, "pd-03-cari-di-tab-kosong");
  // Nomor milik B dicari HR A di tab Semua = sama dengan nomor yang tidak ada.
  await tombolTab(halamanA, "Semua").click();
  await kotak.fill(nomorB);
  await kotak.press("Enter");
  await expect(halamanA.getByRole("heading", { name: "Tidak ada pesanan dengan nomor itu" })).toBeVisible();
  await expect(halamanA.getByText(nomorB, { exact: true })).toHaveCount(0);
});

test("PD-4: BFF menolak status/nomor tidak sah, mirip injeksi, atau terlalu panjang; jumlah dan daftar A tanpa data B", async () => {
  const lunas = await bff(halamanA, "GET", "/v1/corporate/orders?status=paid_awaiting_schedule");
  expect(lunas.status).toBe(200);
  const isi = JSON.parse(lunas.teks) as { data: { items: { order_number: string }[]; status_counts: Record<string, number> } };
  expect(isi.data.items.map((i) => i.order_number)).toEqual(nomorA["paid_awaiting_schedule"]);
  expect(isi.data.status_counts).toEqual({
    total: 6,
    awaiting_payment: 2,
    paid_awaiting_schedule: 1,
    scheduled: 1,
    completed: 1,
    cancelled: 1,
    closed_manually: 0,
  });
  expect(lunas.teks).not.toContain(idPesananB);
  expect(lunas.teks).not.toContain(nomorB);
  const silang = await bff(halamanA, "GET", `/v1/corporate/orders?q=${nomorB}&status=paid_awaiting_schedule`);
  expect(silang.status).toBe(200);
  expect((JSON.parse(silang.teks) as { data: { items: unknown[] } }).data.items).toEqual([]);
  for (const jalur of [
    "/v1/corporate/orders?status=bukan_status",
    `/v1/corporate/orders?status=${encodeURIComponent("paid_awaiting_schedule' OR '1'='1")}`,
    `/v1/corporate/orders?status=${"x".repeat(2_000)}`,
    `/v1/corporate/orders?q=${encodeURIComponent("PK%' OR 1=1--")}`,
    `/v1/corporate/orders?q=${"A".repeat(17)}`,
    `/v1/corporate/orders?q=${"A".repeat(2_000)}`,
  ]) {
    const r = await bff(halamanA, "GET", jalur);
    expect(r.status, jalur.slice(0, 60)).toBe(422);
    expect(rc(r.teks)).toBe(RC.dataTidakValid);
    expect(r.teks).not.toContain(nomorA["completed"]?.[0] ?? "-");
  }
});

test("PD-5: HR B hanya melihat jumlah dan pesanan perusahaannya sendiri", async () => {
  await halamanB.goto(`${E2E.korporat()}/pesanan`);
  await expect(tombolTab(halamanB, "Semua")).toHaveText("Semua 1 pesanan");
  await expect(tombolTab(halamanB, "Lunas, menunggu jadwal")).toHaveText("Lunas, menunggu jadwal 1 pesanan");
  await expect(halamanB.getByRole("row").filter({ hasText: nomorB })).toBeVisible();
  for (const n of Object.values(nomorA).flat()) await expect(halamanB.getByText(n, { exact: true })).toHaveCount(0);
});
