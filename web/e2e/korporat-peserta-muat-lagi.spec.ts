// TD-2421 (lanjutan TD-2321, KEPUTUSAN-3500, KEPUTUSAN-3106): "Tampilkan lebih banyak" di tab Peserta pesanan saat
// satu peserta dihapus di tengah penelusuran. Halaman pertama berisi 50 peserta (UKURAN_HALAMAN_PESERTA); peserta yang
// sudah tampil di halaman itu lalu dihapus muncul lagi di halaman berikutnya sebagai "Peserta tidak lagi terdaftar"
// (kursor keyset, KEPUTUSAN-3400). Layar membuang baris lamanya: tidak ada peserta ganda, namanya tidak tampil lagi,
// dan jumlah baris sama dengan jumlah peserta pesanan.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh korporat-peserta-muat-lagi.spec.ts` (stack sekali pakai;
// KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Data sintetis: perusahaan lewat alur daftar +
// verifikasi, paket/peserta/pesanan lewat fixture SQL superuser (lib/katalog.ts, lib/peserta-pesanan.ts, lib/tagihan.ts;
// pola KEPUTUSAN-970/974/976). Penanda hapus pada baris snapshot pesanan diisi pekerja privasi di produksi (TD-1840);
// di sini lewat fixture SQL superuser, sama dengan PL-11 di korporat-pelaksanaan.spec.ts.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { LABEL_DOKUMEN, aktivasiDariEmail, dataPerusahaan, daftarPerusahaan, masuk, masukPertama, unggahDokumen, type DataPerusahaan } from "./lib/alur.ts";
import { bff } from "./lib/bff.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin, passwordAcak, sql } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";
import { buatGrupPeserta, type GrupUji } from "./lib/peserta-pesanan.ts";
import { invoiceLewatJatuhTempo } from "./lib/tagihan.ts";

test.describe.configure({ mode: "serial" });

/** Lebih dari satu halaman (50) peserta pesanan. */
const JUMLAH = 52;
const HALAMAN = 50;
/** Nama urut nomor dua digit, sehingga urutan nama sama di collation apa pun. */
const nama = (i: number): string => `Peserta Muat Lagi ${String(i + 1).padStart(2, "0")}`;
/** Peserta kedua (di halaman pertama) yang dihapus di tengah penelusuran. */
const DIHAPUS = 1;

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let perusahaan: DataPerusahaan;
let halaman: Page;
let grup: GrupUji;
let idPesanan = "";

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(900_000);
  pasangTarifPpn(1_000);
  const paket = buatPaket({ awalan: "Muat Lagi", hargaRekanan: 10_010, marginBp: 1_000, min: 1, maks: 100, onsite: false });
  const verifikator = await buatAdmin("verifikator-muat-lagi", ["verifier"]);
  const vp = await konteksBaru(browser);
  await masuk(vp, E2E.backoffice(), verifikator.akun);

  // Perusahaan Aktif dengan satu HR yang sudah masuk (persiapan; alurnya diuji di korporat-cr021).
  perusahaan = dataPerusahaan("M");
  const hr = akunBaru(perusahaan.emailHr, passwordAcak());
  halaman = await konteksBaru(browser, true);
  await halaman.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(halaman, perusahaan);
  await aktivasiDariEmail(halaman, hr, emailTerpakai);
  await masukPertama(halaman, E2E.korporat(), hr);
  await halaman.goto(`${E2E.korporat()}/verifikasi`);
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(halaman, label, 70 + i * 35);
  await vp.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await vp.getByRole("button", { name: `Buka pengajuan ${perusahaan.namaBadan}` }).click();
  await vp.getByRole("region", { name: "Detail perusahaan" }).getByRole("button", { name: "Setujui" }).click();
  await expect(vp.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();

  // Pesanan dengan 52 peserta beku (snapshot US-1906 AC2), nama berurutan nomor.
  grup = buatGrupPeserta(perusahaan.nib, perusahaan.emailHr, "Muat Lagi", JUMLAH);
  const invoice = invoiceLewatJatuhTempo(perusahaan.nib, perusahaan.emailHr, paket.namaLayanan, JUMLAH, 0);
  idPesanan = sql(E2E.dbSuperuser(), "SELECT corporate_order_id::text FROM app.b2b_invoice WHERE id = :'id'", { id: invoice.id });
  sql(
    E2E.dbSuperuser(),
    `UPDATE app.corporate_participant p
        SET full_name = 'Peserta Muat Lagi ' || lpad(x.n::text, 2, '0')
       FROM unnest(string_to_array(:'peserta', ',')::uuid[]) WITH ORDINALITY AS x(id, n)
      WHERE p.id = x.id;
     INSERT INTO app.corporate_order_participant
         (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date, employee_number)
       SELECT uuidv7(), :'pesanan'::uuid, p.corporate_client_id, p.id, p.full_name, p.email, p.birth_date, p.employee_number
         FROM app.corporate_participant p
        WHERE p.id = ANY (string_to_array(:'peserta', ',')::uuid[]);`,
    { peserta: grup.peserta.join(","), pesanan: idPesanan },
  );
  expect(
    sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.corporate_order_participant WHERE corporate_order_id = :'pesanan'", {
      pesanan: idPesanan,
    }),
  ).toBe(String(JUMLAH));
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

const tabel = (p: Page) => p.getByRole("table", { name: "Peserta pesanan" });
/** Baris data (tanpa baris kepala). */
const barisData = (p: Page) => tabel(p).locator("tbody").getByRole("row");

test("ML-1: peserta yang dihapus sesudah halaman pertama tampil tidak ganda saat 'Tampilkan lebih banyak': baris lamanya hilang, muncul sekali sebagai 'Peserta tidak lagi terdaftar' di urutan terakhir (TD-2421, TD-2321, KEPUTUSAN-3106)", async () => {
  await halaman.goto(`${E2E.korporat()}/pesanan/${idPesanan}/peserta`);
  await expect(tabel(halaman)).toBeVisible();
  await expect(barisData(halaman)).toHaveCount(HALAMAN);
  await expect(barisData(halaman).nth(DIHAPUS)).toContainText(nama(DIHAPUS));
  await expect(halaman.getByText(`Menampilkan ${String(HALAMAN)} dari ${String(JUMLAH)} peserta`)).toBeVisible();
  const lagi = halaman.getByRole("button", { name: "Tampilkan lebih banyak" });
  await expect(lagi).toBeVisible();

  // Dihapus di tengah penelusuran: halaman pertama masih menampilkan namanya sampai halaman berikutnya dimuat.
  const idDihapus = grup.peserta[DIHAPUS] ?? "";
  sql(
    E2E.dbSuperuser(),
    `UPDATE app.corporate_order_participant SET deleted_at = now(), delete_reason = 'Uji E2E peserta dihapus'
      WHERE corporate_order_id = :'pesanan'::uuid AND corporate_participant_id = :'peserta'::uuid`,
    { pesanan: idPesanan, peserta: idDihapus },
  );
  await expect(tabel(halaman).getByText(nama(DIHAPUS))).toHaveCount(1);

  await lagi.click();
  // Satu baris per peserta: 52, bukan 53 (baris lama dibuang, keadaan terbaru dari server dipakai).
  await expect(barisData(halaman)).toHaveCount(JUMLAH);
  await expect(halaman.getByText(`Menampilkan ${String(JUMLAH)} dari ${String(JUMLAH)} peserta`)).toBeVisible();
  await expect(lagi).toHaveCount(0);
  await expect(tabel(halaman).getByText(nama(DIHAPUS))).toHaveCount(0);
  const tidakTerdaftar = barisData(halaman).filter({ hasText: "Peserta tidak lagi terdaftar" });
  await expect(tidakTerdaftar).toHaveCount(1);
  await expect(barisData(halaman).last()).toContainText("Peserta tidak lagi terdaftar");
  await expect(tidakTerdaftar).not.toContainText("@");
  await expect(tidakTerdaftar.getByRole("button")).toHaveCount(0);
  // Peserta lain tetap urut nama dan masing-masing tampil sekali, termasuk dua peserta halaman kedua.
  const namaTampil = (await barisData(halaman).locator("th").allInnerTexts()).map((t) => t.split("\n")[0]?.trim() ?? "");
  const harapan = Array.from({ length: JUMLAH }, (_, i) => i)
    .filter((i) => i !== DIHAPUS)
    .map(nama);
  expect(namaTampil.slice(0, JUMLAH - 1)).toEqual(harapan);
  await cuplik(halaman, "ml-1-muat-lagi-peserta-dihapus");

  // API halaman kedua: peserta itu tanpa nama dan kontak, di bagian tidak terdaftar (sumber layar, KEPUTUSAN-3106).
  const r = await bff(halaman, "GET", `/v1/corporate/orders/${idPesanan}/participants`);
  expect(r.status, r.teks).toBe(200);
  expect(r.teks).not.toContain(nama(DIHAPUS));
});
